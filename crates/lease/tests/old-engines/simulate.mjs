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
const PROBE = "getprop ro.serialno; getprop ro.product.model; getprop ro.kernel.qemu; getprop ro.boot.qemu; cat /proc/sys/kernel/random/boot_id";

class Host {
  constructor(scenario) {
    Object.assign(this, structuredClone(scenario.world));
    this.endpoint = { key: "tcp:127.0.0.1:5037", port: 5037 };
    this.events = [];
    this.timers = [];
    this.ids = 0;
    this.launches = 0;
  }
  isListed(it) { return it.listed && this.clock >= (it.listedAt ?? 0); }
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
      heldShell: async (serial, command) => {
        const result = await this.shell(serial, command);
        return { ok: true, ...result };
      },
      heldSdk: async (program, args, identified) => {
        const it = (pid) => ({ pid, startSec: 1, startUsec: pid });
        identified(it(7000), it(7001), 7001);
        const [operation, name] = args;
        this.avdList = this.avdList.filter((avd) => avd.name !== name);
        if (operation === "create") this.avdList.push({ name, path: `/avds/${name}.avd` });
        this.events.push(args.join(" "));
        return { ok: true, exitCode: 0, stdout: "", stderr: "", exitReported: true };
      },
      launch: async ({ program, args }, progress) => this.launch(program, args, progress),
    });
  }

  async launch(program, args, progress) {
    const plan = this.launchPlan;
    if (plan.refused) throw Object.assign(new Error("refused"), { code: "EMULATOR_START_FAILED" });
    const pid = 5000 + 10 * this.launches++;
    const start = { pgid: pid, startSec: Math.floor(this.clock / 1000), startUsec: pid };
    progress.identified({ pid, ...start });
    progress.granted();
    this.events.push(`launch ${args.join(" ")}`);
    if (plan.execFails) return { kind: "exec-failed", errno: 2 };
    const line = args.join(" ");
    const qemu = this.binaries(args).qemu;
    const emulatorPid = plan.becomes ? pid : pid + 1;
    if (!plan.becomes) this.processes.push({ pid, ...start, args: `${program} ${line}`, path: program });
    this.processes.push({ pid: emulatorPid, ...start, args: `${qemu} ${line}`, path: qemu });
    this.emulators.push({
      ...plan.emulator, serial: `emulator-${args[3]}`, avd: args[1], pid: emulatorPid,
      listedAt: this.clock + plan.listedAfter, bootedAt: this.clock + plan.bootedAfter,
    });
    if (plan.exitsAfter !== null) {
      const gone = (process) => process.pgid === pid && process.args.includes("-avd");
      if (plan.leaves) this.processes.push({ pid: pid + 2, ...start, args: "/sdk/emulator/helper", path: "/sdk/emulator/helper" });
      this.timers.push({ at: this.clock + plan.exitsAfter, run: () => this.end(gone) });
    }
    return { kind: "possibly-launched" };
  }
  binaries(options) {
    const suffix = options.includes("-no-window") ? "-headless" : "";
    return { launcher: "/sdk/emulator/emulator", qemu: `/sdk/emulator/qemu/darwin-aarch64/qemu-system-aarch64${suffix}` };
  }
  logPath(avd, id) { return `/logs/${avd}-${id}.log`; }
  async bindProbe(port) {
    return !this.busyPorts.includes(port) && !this.emulators.some((it) => [port, port - 1].includes(Number(it.serial.slice(9))));
  }

  async avds() { this.check("avds"); return this.avdList; }
  async resolveAvd(name) { return this.avdList.find((avd) => avd.name.toLowerCase() === name.toLowerCase())?.path ?? null; }
  async adbDevices() {
    this.check("adb");
    this.isReading = false;
    const phones = (this.phones ?? []).map((it) => ({ serial: it.serial, state: it.state ?? "device" }));
    return this.emulators.filter((it) => this.isListed(it)).map((it) => ({ serial: it.serial, state: it.offline ? "offline" : "device" })).concat(phones);
  }
  async avdName(serial) {
    const emulator = this.emulator(serial);
    if (emulator.consoleDead) throw new Error("console");
    return emulator.avd;
  }
  // Phones are all asked at once, which counts as one event.
  readPhone(phone, command) {
    if (command !== PROBE) throw new Error(`unknown command: ${command}`);
    if (this.isReading) this.events[this.events.length - 1] += `, ${phone.serial}`;
    else this.events.push(`read ${phone.serial}`);
    this.isReading = true;
    if (phone.silent) throw new Error("silent");
    const stdout = ["hardware", "model", "qemu", "none", "bootId"].map((name) => phone[name] ?? "").join("\n");
    return { stdout, stderr: "", exitCode: 0 };
  }
  async shell(serial, command) {
    const phone = this.phones?.find((it) => it.serial === serial);
    if (phone) return this.readPhone(phone, command);
    const emulator = this.emulator(serial);
    if (!emulator || !this.isListed(emulator) || emulator.offline || emulator.guestHangs) throw new Error("guest");
    const marker = "/data/local/tmp/androperator-lease";
    const ok = (stdout) => ({ stdout, stderr: "", exitCode: 0 });
    if (command === "cat /proc/sys/kernel/random/boot_id") return ok(`${emulator.bootId}\n`);
    if (command === `cat ${marker} 2>/dev/null`) return ok(`${emulator.marker}\n`);
    if (command === "getprop sys.boot_completed") return ok(this.clock >= (emulator.bootedAt ?? 0) ? "1\n" : "\n");
    if (command.startsWith("settings put global ")) {
      this.check("settings");
      // One event for both settings, which the new version sends together.
      const event = `settings ${serial}`;
      if (this.events.at(-1) !== event) this.events.push(event);
      return ok("");
    }
    const write = /^echo (\w+) > (\S+) && cat (\S+)$/.exec(command);
    if (write && write[2] === marker && write[3] === marker) {
      this.check("writeMarker");
      emulator.marker = write[1];
      return ok(`${write[1]}\n`);
    }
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

// As Androperator does it.
async function start(engine, { avd, mode, headless, lease, developerOptions }) {
  const started = await engine.startOrdinary({ name: avd, mode, headless, lease });
  if (developerOptions) {
    const { serial, handle } = started;
    const target = await engine.pinTarget(lease ? { lease } : handle ? { handle } : { serial });
    for (const key of ["development_settings_enabled", "adb_enabled"]) {
      await engine.writeDeviceSetting(target, { namespace: "global", key, value: "1" });
    }
  }
  return { avd: started.avdName, serial: started.serial, started: started.started };
}

async function stop(engine, { serial }) {
  const { avdName, stopped } = await engine.stopOrdinary({ serial });
  return { avd: avdName, serial, stopped };
}

async function change(engine, operation, name) {
  await engine.sdkMutation(operation, name, "/sdk/avdmanager", [operation === "delete" ? "delete" : "create", name]);
  return { done: true };
}

const operations = {
  create: (engine, { avd, replace }) => change(engine, replace ? "replace" : "create", avd),
  delete: (engine, { avd }) => change(engine, "delete", avd),
  start,
  stop,
  check: (engine, { lease }) => engine.check({ lease }),
  renew: (engine, { lease }) => engine.renew({ lease, ttlSeconds: 600 }),
  release: (engine, { lease, stop }) => engine.release({ lease, stop }),
  acquire: (engine, { name, ...request }) => engine.acquire({ purpose: "test", ttlSeconds: 600, ...request }),
  restart: (engine, { lease }) => engine.restart({ lease }),
  recover: (engine, { avd }) => engine.recover({ avd }),
  status: (engine) => engine.status(),
  acquirePhone: (engine, { name, ...request }) => engine.phones.acquire({ purpose: "test", ttlSeconds: 600, ...request }),
  checkPhone: (engine, { lease, serial }) => engine.phones.check({ lease, serial }),
  renewPhone: (engine, { lease }) => engine.phones.renew({ lease, ttlSeconds: 600 }),
  releasePhone: (engine, { lease }) => engine.phones.release({ lease }),
  hold: (engine, { phone, note }) => engine.phones.hold({ phone, note }),
  unhold: (engine, { phone }) => engine.phones.unhold({ phone }),
};

async function run(scenario) {
  const root = fs.mkdtempSync(join(tmpdir(), "old-engine-"));
  try {
    const store = new LeaseStore(root);
    store.ensure();
    const leases = join(root, "leases");
    const phones = join(root, "phones");
    for (const [folder, records] of [[leases, scenario.records], [phones, scenario.phones ?? {}]]) {
      for (const [name, record] of Object.entries(records)) {
        fs.writeFileSync(join(folder, `${name}.json`), typeof record === "string" ? record : JSON.stringify(record));
      }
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
    const filed = (folder) => Object.fromEntries(fs.readdirSync(folder).sort().map((file) => {
      const text = fs.readFileSync(join(folder, file), "utf8");
      try { return [file, JSON.parse(text)]; } catch { return [file, text]; }
    }));
    const markers = Object.fromEntries(host.emulators.map((it) => [it.serial, it.marker]));
    return { result, records: filed(leases), phones: filed(phones), events: host.events, markers, clock: host.clock, corrupt: store.read().corrupt.map((it) => it.name) };
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

const results = [];
for (const scenario of JSON.parse(fs.readFileSync(0, "utf8"))) results.push(await run(scenario));
process.stdout.write(`${JSON.stringify(results).replaceAll(tmpdir(), "")}\n`);
