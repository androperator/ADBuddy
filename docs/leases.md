# How leases work

A lease reserves an Android emulator for one person or agent. This page has the rules
that `crates/lease` follows. The `adbuddy` command does not offer leases yet.

`@androperator/emulator` 0.4 follows the same rules on the same files. Where the two
differ is [listed below](#differences-from-version-04).

## Records

Everything is in `~/.androperator/devices`, whatever `HOME` says. A record is a JSON file
in `leases/`, named after its AVD. One lock covers all of them.

| Kind | Says that |
| --- | --- |
| `lease` | Someone holds the AVD. It is `booting`, `ready`, `stopping` or `failed` |
| `idle` | A finished lease left its emulator running for the next holder |
| `ordinary` | Something starts or stops the emulator without a lease |
| `sdk` | An SDK command is writing the AVD's files |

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
  operation that sees this notes it in the record.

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

## Operations

Each first finishes what an earlier one left undone, except `check` and `renew`. Holders can
use all of these while leases are paused for maintenance.

| Operation | Does |
| --- | --- |
| `check` | Confirms the lease, its emulator, its Android boot and its marker on the device. Changes nothing |
| `renew` | Sets a new end. Also brings back an expired lease that nobody took over |
| `release` | Leaves an emulator that is still ours `idle`, and gives up a foreign one. Stops one that was never confirmed |
| `release` with stop | Also stops the emulator, even if Android on it hangs |
| `recover` | For a person: clears an AVD's records that are no longer in force, and stops what they started |

A lease is no longer in force once it has expired or failed, its worktree on this Mac was
deleted, or it has been stopping for five minutes. That alone frees nothing.

`recover` is the only operation that uses signals. It first asks the emulator to stop. If
that does not help and the launch still runs, it sends SIGTERM to the process group, then
SIGKILL. Each goes only to a process that still has the recorded ID, start time and group.

Canceling ends a wait as if its time had run out, and `recover` then sends no more signals.
The record stays, and says what was going on.

## Differences from version 0.4

These are on purpose. `tests/agreement.rs` puts both in the same situations and accepts no
other difference in records, actions, results, error codes or the names of error details.
New details and other wording are fine.

- `release` with stop does not need the marker to be cleared. The emulator goes away.
- `release` with stop still waits for a stop already on record when the process that serves
  the emulator cannot be identified. It sends nothing.
- `recover` clears a launch that was planned but never started, even if the Mac's boot
  cannot be read.
- `recover` clears a deleted AVD's record once the launcher has ended, even if something
  remains in its process group. It already did so for other AVDs.
  A launcher that could not run the emulator at all does not count either.
- The record of a deleted AVD also stays while adb still lists an emulator with its name.
  If the AVD was renamed instead, an emulator listed by its former name still runs it.
- `recover` does not use signals after it is canceled, and signals a process group only if
  the launch leads it.
- A worktree counts as deleted only if its folder is not there, not if it cannot be read.
- If several processes listen on an emulator's port, their IDs are in the message, not in
  `listeners`.

Version 0.4.0 also lacks three fixes from 0.4.1: it does not know a launcher that became the
emulator, it trusts a process ID that was reused, and it waits for what waiting cannot
change.
