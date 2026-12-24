// Drives a published version of @androperator/emulator on a folder of the test's choice.
// Usage: node engine.mjs VERSION COMMAND [ARGUMENTS]
import { readFileSync, writeFileSync } from "node:fs";
import { hostname } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const [version, command, ...args] = process.argv.slice(2);
const folder = join(dirname(fileURLToPath(import.meta.url)), "node_modules", `engine-${version}`);
const load = (name) => import(join(folder, "dist/lease", `${name}.js`));
const { LeaseStore } = await load("store");
const { NodeHost } = await load("nodeHost");
const { parseRecord, parsePhoneRecord } = await load("records");
const helper = join(folder, "helper/darwin-arm64/lease-helper");

const input = () => JSON.parse(readFileSync(0, "utf8"));
// A strict reader refuses half a surrogate pair, which one test puts in a record.
const print = (value) => process.stdout.write(`${JSON.stringify(value).replaceAll("\\ud83d", "?")}\n`);
const stdinEnd = () => new Promise((resolve) => process.stdin.on("end", resolve).resume());
const host = (root, lockTimeoutMs) => new NodeHost({
  helper, store: new LeaseStore(root), lockTimeoutMs,
  endpoint: { key: "tcp:127.0.0.1:1", port: 1 }, emulatorPath: "/none", avds: async () => [],
});

const attempt = (ask) => {
  try { return ask(); } catch (error) {
    if (typeof error.code !== "string") throw error;
    return { code: error.code };
  }
};

const at = "2026-12-24T01:02:03.004Z";
const later = "2027-01-02T03:04:05.006Z";
const identity = { pid: 4321, startSec: 1798092187, startUsec: 45 };
const session = { bootId: "0b2f7a52-8a1c-4e9e-9a53-0a3c5f1d2e4b", process: identity };
const launch = {
  id: "0123abcd", mode: "cold", pid: 4321, pgid: 4321, startSec: 1798092187, startUsec: 45,
  hostBoot: "A-BOOT", launcher: { path: "/sdk/emulator", sha256: "a".repeat(64) },
  qemu: { path: "/sdk/qemu", sha256: "b".repeat(64) }, options: ["-no-window", ""],
  log: "/logs/one.log", phase: "possibly-launched", registered: true,
};
const intent = { ...launch, pid: null, pgid: null, startSec: null, startUsec: null, phase: "intent", registered: false };

function samples() {
  const base = { schema: 2, avd: "Pixel_9", path: "/avds/Pixel_9.avd", endpoint: "tcp:127.0.0.1:5037", note: null, createdAt: at, updatedAt: at };
  const place = { serial: "emulator-5554", port: 5554 };
  const lease = {
    ...base, ...place, id: "89abcdef", kind: "lease",
    owner: { label: "agent é", worktree: "/work", host: null }, purpose: "a \"test\"\n",
    acquiredAt: at, expiresAt: later, pinned: false, replaces: null,
  };
  const ordinary = { ...base, ...place, id: "res-89abcdef", kind: "ordinary", replaces: "pixel_9" };
  const owner = { label: null, worktree: null, host: "mac.local" };
  return {
    avd: [
      { ...lease, state: "booting", session: null, launch, expected: null },
      { ...lease, state: "booting", session: null, launch: intent, expected: null },
      { ...lease, state: "booting", session: null, launch: null, expected: session, note: "handed over" },
      { ...lease, state: "ready", session, launch, pinned: true },
      { ...lease, state: "stopping", session, launch: null, stoppingSince: at },
      { ...lease, state: "stopping", session: null, launch, stoppingSince: at },
      { ...lease, state: "failed", session: null, launch: { ...launch, phase: "exec-failed", registered: false } },
      { ...lease, state: "failed", session, launch: null },
      { ...base, ...place, id: "idle-89abcdef", kind: "idle", state: "idle", session, releasedBy: "0123abcd" },
      { ...ordinary, state: "booting", session: null, launch: { ...launch, phase: "granted" }, deadline: later },
      { ...ordinary, state: "failed", session: null, launch: { ...launch, phase: "identified" }, deadline: later },
      { ...ordinary, state: "stopping", session: { ...session, bootId: null }, launch: null, stoppingSince: at },
      { ...ordinary, state: "stopping", session: null, launch, deadline: later, stoppingSince: at },
      { ...base, id: "res-89abcdef", kind: "sdk", state: "writing", operation: "replace", name: "Pixel_9", helper: identity, child: identity, pgid: 4321, hostBoot: "A-BOOT" },
      { ...base, id: "res-89abcdef", kind: "sdk", state: "writing", operation: "create", name: "Pixel_9", helper: identity, child: null, pgid: 4321, hostBoot: "A-BOOT" },
    ],
    phone: [
      { schema: 2, kind: "phone", id: "0123abcd", phone: "R5CTEST1", model: "S22", owner, purpose: "p", acquiredAt: at, expiresAt: later },
      { schema: 2, kind: "hold", phone: "R5CTEST1", model: null, note: null, createdAt: at, endedLease: null },
      { schema: 2, kind: "hold", phone: "R5CTEST1", model: "S22", note: "mine", createdAt: at, endedLease: "0123abcd" },
    ],
  };
}

const commands = {
  samples: () => print(samples()),

  // [{ phone, name, text }] with the text in base64: whether each is a valid record.
  judge: () => print(input().map(({ phone, name, text }) => {
    const parse = phone ? parsePhoneRecord : parseRecord;
    // As the store reads files.
    const parsed = parse(Buffer.from(text, "base64").toString("utf8"), name, "file");
    return parsed.kind === "corrupt" ? { valid: false, reason: parsed.reason } : { valid: true, record: parsed };
  })),

  write: async (root) => {
    const { avd = [], phone = [] } = input();
    const store = new LeaseStore(root);
    await host(root).withLock(async () => {
      for (const record of avd) store.write(record);
      for (const record of phone) store.writePhone(record);
    });
  },

  read: async (root) => {
    const store = new LeaseStore(root);
    print({ avd: store.read(), phone: store.readPhones(), maintenance: store.maintenance() });
  },

  // Adds one to the number in a file, holding the lock each time.
  count: async (root, file, times) => {
    for (let i = 0; i < Number(times); i++) {
      await host(root).withLock(async () => {
        const seen = Number(readFileSync(file, "utf8"));
        await new Promise((resolve) => setTimeout(resolve, 1));
        writeFileSync(file, String(seen + 1));
      });
    }
  },

  hold: (root) => host(root).withLock(async () => { print("locked"); await stdinEnd(); }),

  try: async (root) => {
    try {
      await host(root, 50).withLock(async () => undefined);
      print("free");
    } catch (error) {
      print(error.code);
    }
  },

  // Launches a program and stays, as the Mac app would.
  launch: async (root, log, program, ...rest) => {
    const process = {};
    const outcome = await host(root).withLock((section) => section.launch(
      { program, args: rest, env: {}, log },
      { identified: (identity) => Object.assign(process, identity), granted: () => undefined }));
    print({ ...process, outcome: outcome.kind });
    await stdinEnd();
  },

  // [{ home, sdk: [{ operation, name, path }] }]: the AVDs in each folder, and whether the
  // files of an SDK command are whole. An error's code if it cannot tell.
  discover: async () => {
    const { discoverAvds, sdkFilesConsistent } = await load("discovery");
    print(input().map(({ home, sdk }) => ({
      avds: attempt(() => discoverAvds(home)),
      whole: sdk.map((record) => attempt(() => sdkFilesConsistent(record, home))),
    })));
  },

  // [environment]: the adb server and the AVD folder that each one chooses.
  environments: async () => {
    const { resolveEndpoint } = await load("endpoint");
    const { leaseAvdHome } = await load("discovery");
    print(input().map((env) => ({ endpoint: attempt(() => resolveEndpoint(env).key), home: leaseAvdHome(env) })));
  },

  // Does one operation as the published program would, on stand-ins for adb and the emulator.
  operate: async (root, emulatorPath, name) => {
    const { createLeaseEngine } = await load("factory");
    const engine = createLeaseEngine({ root, emulatorPath, env: process.env });
    try {
      print({ ok: (await engine[name](input())) ?? null });
    } catch (error) {
      if (typeof error.code !== "string") throw error;
      print({ code: error.code, message: error.message, details: error.details ?? null });
    }
  },

  // Does one operation as the published program would, on stand-ins for adb and the emulator.
  operate: async (root, emulatorPath, name, request) => {
    const { createLeaseEngine } = await load("factory");
    const engine = createLeaseEngine({ root, emulatorPath, env: process.env });
    const [, method, phone] = /^(.*?)(Phone)?$/.exec(name);
    try {
      print({ ok: (await (phone ? engine.phones : engine)[method](JSON.parse(request))) ?? null });
    } catch (error) {
      if (typeof error.code !== "string") throw error;
      print({ code: error.code, message: error.message, details: error.details ?? null });
    }
  },

  containment: async () => print((await load("containment")).packagedContainmentAllowlist()),

  // What it knows about a process, and whether it takes it for a running launch.
  observe: async (pid, pgid, startSec, startUsec) => {
    const { Observation } = await load("observe");
    const it = host("/none");
    const hostBoot = await it.hostBoot();
    const [info] = (await it.procinfo([Number(pid)])).values();
    const alive = await new Observation(it, () => []).ownLaunchAlive({
      ...launch, hostBoot, pid: Number(pid), pgid: Number(pgid), startSec: Number(startSec), startUsec: Number(startUsec),
    });
    print({ info, alive, hostBoot, hostname: hostname() });
  },
};
await commands[command](...args);
