# How leases work

A lease reserves an Android emulator or phone for one person or agent. This page has the
rules that `crates/lease` follows. [`adbuddy lease`](cli.md#lease) has the commands.

`@androperator/emulator` 0.4 follows the same rules on the same files. Where the two
differ is [listed below](#differences-from-version-04).

## Records

Everything is in `~/.androperator/devices`, whatever `HOME` says. An emulator's record is a
JSON file in `leases/`, named after its AVD. A phone's is in `phones/`, named after its
hardware serial. One lock covers all of them.

| Kind | Says that |
| --- | --- |
| `lease` | Someone holds the AVD. It is `booting`, `ready`, `stopping` or `failed` |
| `idle` | A finished lease left its emulator running for the next holder |
| `ordinary` | Something starts or stops the emulator without a lease |
| `sdk` | An SDK command is writing the AVD's files |
| `phone` | Someone holds the phone |
| `hold` | The phone's owner keeps everyone off it |

`records.rs` holds the exact fields. A file that does not match them is **corrupt**.
Nothing is guessed from it, and it blocks its AVD until someone removes it.

An AVD is its folder, with links resolved, because several names can lead to one folder. A
folder with more than one record is in **conflict**: only `renew` and `recover` still work.

## What is known about an emulator

Each question can be answered with yes, no or *cannot tell*. Cannot tell is an error that
leaves the record as it is. It never counts as no.

- **Running:** adb lists an emulator whose console gives one of the folder's names, or a
  process has `-avd NAME` or `@NAME` in its arguments. If one listed emulator cannot be
  identified, it could be any AVD, so nothing is known about any of them.
- **In its session:** adb lists the record's serial for this folder, the same process serves
  it, and Android has not restarted since. A restarted emulator is no longer the lease's.
- **Alive launch:** the process the record started still runs, or its process group has
  members, and the Mac has not restarted. Process IDs are compared with their start time.
- **Registered launch:** the launch is alive and serves the record's serial. The first
  operation that sees this and may change the record notes it there.

An operation then finds one of these:

| State | Meaning |
| --- | --- |
| Ours | The emulator is in the record's session |
| Own, registered | The record's own launch, not confirmed yet or already stopping |
| Own, unregistered | The launch runs, but was never seen as an emulator |
| Foreign | Something else runs the AVD now |
| Absent | Nothing runs it |

## Stopping, and when a record may go

1. The record is marked `stopping` before anything is sent to the emulator, so that a tool
   that dies halfway leaves that on record. Nothing undoes it.
2. Only an emulator just found to be the record's own is asked to stop.
3. The record goes once the emulator is **gone**: nothing runs the AVD, and the launch is
   not alive. After 30 seconds without that, the record stays.

A launch that was never seen as an emulator might have left a process outside its group.
It counts as gone only for emulator versions known not to do that, which
`containment-allowlist.json` lists. `recover` does not require this.

A stopping record is never given to someone else. A foreign emulator is never stopped.

## Starting

1. A lease in state `booting` is filed, with a new launch, before anything runs.
2. The new process waits until its ID is on record. Only then may it become the emulator.
   So whatever runs, some record knows of it, even if the tool dies at that moment.
3. The lock is let go while Android boots, which takes minutes. Anyone may act on the lease
   meanwhile, so each look at it checks that it still waits for the same launch.
4. Once Android is up, the lease's marker is written, and the boot ID is read before and
   after. The lease is `ready` with that session.

An emulator that runs already goes through the last step only. Until that succeeds,
nothing on record changes. The marker may have been written by then, so `check` can fail
for an earlier holder who renews an expired lease.

An emulator that ends early or does not boot in time is stopped, and its lease goes. After
`restart`, or if something may be left, the lease stays as `failed`, or as `stopping` if the
emulator was told to stop and has not gone. Canceling a boot also marks the lease `failed`,
and the emulator goes on: `release` with stop, or `restart`, deals with it once adb lists it.
`recover` can do so at any time.

If a lease may have been made, the error names it and its log, because the caller has no
other way to learn the ID. An error never names anyone else's lease except in `holder`,
and in `records` when `recover` leaves one in place: the ID is all it takes to release a lease.

Ports go from 5554 to 5584, because Android tools look for emulators only there. A port that
is in any record is taken. Only a few emulator options are allowed, because others could
change the port or the AVD.

## Phones

A phone is known by its hardware serial, so USB and Wi-Fi are one phone. `adb` can have
several names for it. They count as one phone only if they also report the same boot ID,
because some devices share a serial from the factory. An emulator added with `adb connect`
is not a phone.

Leases only read a phone, and never while they hold the lock, because a slow phone would
keep everyone waiting. So an operation finds the phone, takes the lock, and decides by the
record as it is then. Someone who waits for a phone does not touch it until its lease is
gone.

A phone's lease ends only by its time, its worktree, `release` or a hold. It goes on while
the phone restarts or is away, and `renew` and `release` need neither phone nor `adb`.

`hold` ends the lease at once and says whose it was. It stays until `unhold`. Holding a phone
again only changes the note. Both also work during maintenance.

## Status

`status` changes nothing. It fails if it cannot tell what an emulator is, but a phone that
does not answer is only listed as unidentified, because it says nothing about the others.

`holder` answers for one device without the lock, so it waits for nobody. It reads the records
until two looks agree, because a record that moves to another name could be missed by one. A
lease whose recorded process still runs, and a phone's record under the serial asked for, answer
at once. A phone on USB is free at once if only emulators have records.
Otherwise it asks only that device what it is, and then reads the records again. It says
that nobody has a device only if that is certain.

## Operations

These are for emulators. Each first finishes what an earlier one left undone, except `check` and `renew`. Holders can
use all but the first two while leases are paused for maintenance.

| Operation | Does |
| --- | --- |
| `acquire` | Gets an AVD by name, or any that fits. Takes over an idle emulator or starts one. Can wait for one in use |
| `restart` | Stops the lease's emulator and starts it again, on the same port if that is free |
| `check` | Confirms the lease, its emulator, its Android boot and its marker on the device. Changes nothing |
| `renew` | Sets a new end. Also brings back an expired lease that nobody took over |
| `release` | Leaves an emulator that is still ours `idle`, and gives up a foreign one. Stops one that was never confirmed |
| `release` with stop | Also stops the emulator, even if Android on it hangs |
| `recover` | For a person: clears an AVD's records that are no longer in force, and stops what they started |

A lease is no longer in force once it has expired or failed, its worktree on this Mac was
deleted, or it has been stopping for five minutes. That alone frees nothing. Someone has to
ask `acquire` for that AVD by name, and to reclaim it. An emulator that runs without a lease
also has to be asked for: by name, and to take it over.

`recover` is the only operation that uses signals. It first asks the emulator to stop,
unless its AVD was deleted. If that does not help and the launch still runs, it sends SIGTERM
to the process group, then SIGKILL. Each goes only to a process that still has the recorded ID, start time and group.

If the adb server does not start, `recover` still ends a launch on record, and its error says
in `adbServer` what went wrong.

Canceling before anything has changed changes nothing, though a record of something that is
gone already may still be cleared. Once a stop has begun, canceling ends
the wait for it as if its time had run out: the error is `LEASE_NOT_GONE`, and `recover` sends
no more signals.
The record stays, and says what was going on.

## Without a lease

`emulator start` and `emulator stop` follow the same rules.

- A start files a reservation with its launch before anything runs, as a lease would. It lasts
  for the time limit and a minute more, and ends once Android is up. Once adb lists the
  emulator, any other lease command may end it sooner. From then on the
  emulator runs without a lease, and an idle one is no longer handed on.
- Neither touches an AVD that someone has leased, even if that lease is no longer in force, or
  that is reserved.
- A start that takes too long or is canceled leaves its emulator. One that ends early leaves
  nothing, or a reservation in state `failed` if that cannot be shown.
- A start for a lease works like `restart`, but only if the lease's emulator is not running.

## Creating and deleting AVDs

These change no records. The files of a new AVD are made in a hidden folder without the lock,
because `avdmanager` takes seconds and can hang. Under the lock, `create` and `delete` make
sure that nobody has the AVD and move its files. That is a few renames, and if one fails, the
others are undone. The old files are erased once the lock is free.

`create` checks before the work, so that a refusal comes at once, and again before the move,
because someone may have taken the name or the AVD meanwhile.

Nobody may have the AVD: no lease, even one that is no longer in force, no reservation, and no
emulator that runs it. An idle record goes once its emulator has. A folder that another AVD or
a record uses is left alone, too.

A command that is killed can leave a hidden `.adbuddy-` folder. A later `create` in the same
AVD folder erases those that are over a day old. Old files of an AVD that was kept outside the
AVD folder stay beside where they were, and are not found.

## Differences from version 0.4

These are on purpose. `tests/agreement.rs` puts both in the same situations and accepts no
other difference in records, actions, results, error codes or the names of error details.
New details and other wording are fine.

- `release` with stop, and `restart`, do not need the marker to be cleared. The emulator goes
  away.
- Both also wait for the emulator to go when the process that serves it cannot be identified.
  They send nothing.
- `recover` clears a launch that was planned but never started, even if the Mac's boot
  cannot be read.
- `recover` clears a deleted AVD's record once the launcher has ended, even if something
  remains in its process group. It already did so for other AVDs.
  A launcher that could not run the emulator at all does not count either.
- The record of a deleted AVD also stays while adb still lists an emulator with its name.
  If the AVD was renamed instead, an emulator listed by its former name still
  runs it, unless another AVD has that name now.
  0.4 would start a second one.
- `recover` does not use signals after it is canceled, and signals a process group only if
  the launch leads it.
- A worktree counts as deleted only if its folder is not there, not if it cannot be read.
- An emulator is confirmed before a lease takes it over. If that fails, no lease is filed,
  and an idle emulator stays idle. The error says why, where 0.4 has `LEASE_HANDOFF_FAILED`
  for an idle one.
- `acquire` fails if nothing can be known about any emulator. For an AVD that runs but does
  not answer, 0.4 has `ADB_QUERY_FAILED`. Here it is `LEASE_BOOT_UNCONFIRMED` if a lease that
  is no longer in force has it, and `LEASE_RESERVED` if someone is starting or stopping it.
- If the emulator cannot be run, the reason is in the message, not in `errno`.
- A lease that `acquire` clears is removed before the new one is filed, so the new one does
  not name it in `replaces`. The result always names it.
- A launch that was never seen as an emulator and has ended makes `restart` mark the lease
  `failed`, so that `recover` can clear it.
- Once a hold has ended a phone's lease, every operation on that lease is `PHONE_ON_HOLD`,
  also those that are only for emulators.
- Naming an emulator where a phone is meant is `UNSUPPORTED_DEVICE`, not a usage error.
- Without `--worktree`, an owner on another computer has none on record. 0.4 recorded the
  current folder on this Mac.
- `lease list`, `maintenance status` and `--require-empty` are gone. `status` shows all of it.
- `acquire` and `restart` do not return `endpoint`. `status` does.
- If several processes listen on an emulator's port, their IDs are in the message, not in
  `listeners`.
- An AVD that is gone or has another name does not start for its lease.
- A start without a lease writes on a reservation that failed why it did. The reservation
  stays until nothing of the launch is left.
- A start without a lease that takes too long is `EMULATOR_BOOT_TIMEOUT`, where 0.4 has
  `EMULATOR_START_FAILED` if adb never listed the emulator. If only Developer Options failed,
  it is `EMULATOR_SETUP_FAILED`, not `ADB_QUERY_FAILED`.
- A start waits for an idle emulator that does not answer yet, and it stays idle until Android
  is up.
- Creating or deleting an AVD files no record, so it does not need to know when the Mac started.
  It never leaves half an AVD behind for `recover`.
- An AVD whose folder another one uses is never deleted or replaced. A new AVD whose folder
  would be another's is `AVD_FOLDER_SHARED`, not `INVALID_ARGUMENT`.
- `delete` is refused while a record of another AVD is about the usual folder of this one.
- An AVD is only deleted or replaced if its folder is the usual one, `NAME.avd` in the AVD home,
  and not a link, or if the folder is gone. Otherwise that is `AVD_FOLDER_SHARED`, and nothing
  changes. `create` with replace says first who uses the AVD.
- A relative `path=` in an AVD's `.ini` file starts from the AVD home. 0.4, and `adbuddy` up to
  0.1.0-dev.3, start from the current folder, so they may not find such an AVD.
- `check` asks only about its own emulator, so it works, or says what is wrong with
  the lease, where 0.4 has `ADB_QUERY_FAILED` because another one hangs or `ps` fails.
- A stop by serial that only had to finish an earlier one is `EMULATOR_NOT_RUNNING`, not
  `ADB_QUERY_FAILED`.

Version 0.4.0 also lacks three fixes from 0.4.1: it does not know a launcher that became the
emulator, it trusts a process ID that was reused, and it waits for what waiting cannot
change. An emulator that ends during its boot is one such case, so 0.4.0 then has
`EMULATOR_BOOT_TIMEOUT`, not `EMULATOR_START_FAILED`.
