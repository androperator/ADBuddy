// Runs a published version of @androperator/emulator on simulated Macs.
// Usage: node simulate.mjs VERSION < SCENARIOS
//
// `tests/support/simulation.rs` describes a scenario and simulates the same Mac for this
// crate. Keep the two in step.
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// Nothing here has to survive a power cut, and there are thousands of runs.
fs.fsyncSync = () => undefined;
syncBuiltinESMExports();

const folder = join(dirname(fileURLToPath(import.meta.url)), "node_modules", `engine-${process.argv[2]}`);
const load = (name) => import(join(folder, "dist/lease", `${name}.js`));
const { LeaseEngine } = await load("engine");
const { LeaseStore } = await load("store");
const { packagedContainmentAllowlist } = await load("containment");
const containment = packagedContainmentAllowlist();

class Host {
  constructor(scenario) {
    Object.assign(this, structuredClone(scenario.world));
    this.endpoint = { key: "tcp:127.0.0.1:5037", port: 5037 };
    this.events = [];
    this.timers = [];
    this.ids = 0;
  }
  emulator(serial) { return this.emulators.find((it) => it.serial === serial); }
  end(gone) {
    this.processes = this.processes.filter((it) => !gone(it));
    this.emulators = this.emulators.filter((it) => this.processes.some((process) => process.pid === it.pid));
  }
  check(fault) { if (this.faults.includes(fault)) throw Object.assign(new Error(fault), { code: "ADB_QUERY_FAILED" }); }

  now() { return this.clock; }
  async sleep(ms) {
    this.clock += ms;
    for (const timer of this.timers.splice(0)) {
      if (timer.at <= this.clock) timer.run();
      else this.timers.push(timer);
    }
  }
  randomHex() { return (++this.ids).toString(16).padStart(8, "0"); }
  thisHost() { return "test-mac"; }
  pathExists(path) { return !this.missing.includes(path); }
  realPath(path) { return path; }
  async hostBoot() { this.check("hostBoot"); return "BOOT"; }
  async sha256(path) { return this.hashes[path] ?? "0".repeat(64); }

  async withLock(body) {
    return body({
      heldConsoleKill: async (serial) => {
        this.events.push(`kill ${serial}`);
        const emulator = this.emulator(serial);
        if (!emulator || emulator.consoleDead || emulator.ignoresKill) return { ok: true, stdout: "", exitCode: 0 };
        const { pid } = emulator;
        const { pgid } = this.processes.find((process) => process.pid === pid);
        Object.assign(emulator, { offline: true, consoleDead: true });
        this.timers.push({ at: this.clock + emulator.lingers, run: () => this.end((process) => process.pgid === pgid) });
        if (emulator.lingers === 0) await this.sleep(0);
        return { ok: true, stdout: "", exitCode: 0 };
      },
    });
  }

  async avds() { this.check("avds"); return this.avdList; }
  async resolveAvd(name) { return this.avdList.find((avd) => avd.name.toLowerCase() === name.toLowerCase())?.path ?? null; }
  async adbDevices() {
    this.check("adb");
    return this.emulators.filter((it) => it.listed).map((it) => ({ serial: it.serial, state: it.offline ? "offline" : "device" }));
  }
  async avdName(serial) {
    const emulator = this.emulator(serial);
    if (emulator.consoleDead) throw new Error("console");
    return emulator.avd;
  }
  async shell(serial, command) {
    const emulator = this.emulator(serial);
    if (!emulator?.listed || emulator.offline || emulator.guestHangs) throw new Error("guest");
    const marker = "/data/local/tmp/androperator-lease";
    const ok = (stdout) => ({ stdout, stderr: "", exitCode: 0 });
    if (command === "cat /proc/sys/kernel/random/boot_id") return ok(`${emulator.bootId}\n`);
    if (command === `cat ${marker} 2>/dev/null`) return ok(`${emulator.marker}\n`);
    const clear = `if [ "$(cat ${marker} 2>/dev/null)" = "`;
    if (command.startsWith(clear)) {
      this.check("clearMarker");
      if (command === `${clear}${emulator.marker}" ]; then rm -f ${marker}; fi`) emulator.marker = "";
      return ok("");
    }
    throw new Error(`unknown command: ${command}`);
  }

  async ps() { this.check("ps"); return this.processes; }
  async listeners(port) {
    this.check("listeners");
    return this.emulators.filter((it) => it.serial === `emulator-${port}` || it.serial === `emulator-${port - 1}`)
      .flatMap((it) => [it.pid, it.sharedWith]).filter((pid) => pid);
  }
  async procinfo(pids) {
    return new Map(pids.map((pid) => [pid, this.processes.find((process) => process.pid === pid) ?? null]));
  }
  signalGroup(pgid, signal) {
    this.events.push(`${signal} ${pgid}`);
    if (!this.ignored.includes(signal)) this.end((process) => process.pgid === pgid);
  }
}

const operations = {
  check: (engine, { lease }) => engine.check({ lease }),
  renew: (engine, { lease }) => engine.renew({ lease, ttlSeconds: 600 }),
  release: (engine, { lease, stop }) => engine.release({ lease, stop }),
  recover: (engine, { avd }) => engine.recover({ avd }),
};

async function run(scenario) {
  const root = fs.mkdtempSync(join(tmpdir(), "old-engine-"));
  try {
    const store = new LeaseStore(root);
    store.ensure();
    const leases = join(root, "leases");
    for (const [name, record] of Object.entries(scenario.records)) {
      fs.writeFileSync(join(leases, `${name}.json`), typeof record === "string" ? record : JSON.stringify(record));
    }
    const host = new Host(scenario);
    const engine = new LeaseEngine({
      host, store, containment, avdHome: "/avds",
      sdkFilesConsistent: async () => scenario.world.sdkFilesWhole,
    });
    let result;
    try {
      result = { ok: await operations[scenario.operation.name](engine, scenario.operation) };
    } catch (error) {
      if (typeof error.code !== "string") throw error;
      result = { code: error.code, details: error.details ?? {} };
    }
    const records = Object.fromEntries(fs.readdirSync(leases).sort().map((file) => {
      const text = fs.readFileSync(join(leases, file), "utf8");
      try { return [file, JSON.parse(text)]; } catch { return [file, text]; }
    }));
    const markers = Object.fromEntries(host.emulators.map((it) => [it.serial, it.marker]));
    return { result, records, events: host.events, markers, clock: host.clock, corrupt: store.read().corrupt.map((it) => it.name) };
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

const results = [];
for (const scenario of JSON.parse(fs.readFileSync(0, "utf8"))) results.push(await run(scenario));
process.stdout.write(`${JSON.stringify(results).replaceAll(tmpdir(), "")}\n`);
