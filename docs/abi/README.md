# DeSo OS ABI

What a program may rely on, written down once and guarded by tests, so that a program built today keeps working on
later systems without being rebuilt (programs live on `/disk/bin` since v0.80; packages come later).

| File | What |
|---|---|
| [`abi/abi.toml`](../../abi/abi.toml) | **the one source of truth** – every system call (number, arguments in order with types, result, errors, rights, status, since, how it is tested) and every constant (errors, handle kinds and rights, flags, slots, loader limits) |
| [`abi/abi-1.0.lock`](../../abi/abi-1.0.lock), [`abi/abi-1.1.lock`](../../abi/abi-1.1.lock), [`abi/abi-1.2.lock`](../../abi/abi-1.2.lock), [`abi/abi-1.3.lock`](../../abi/abi-1.3.lock) | the frozen ABI 1.0, 1.1, 1.2 and 1.3 – one readable line per entry with its SHA-256, and a total; written once, never edited (each lock holds the previous one's entries unchanged plus the new ones) |
| [`SYSCALLS.md`](SYSCALLS.md) | the system calls and constants for people – generated |
| `sdk/desolib/src/abi.rs` | the constants of the program library `desolib` – generated; the library defines no other public constant |
| `kernel/userspace/abi_generated.rs` | the kernel's half of ABI TEST: the rights table as text and every constant with its kernel path – generated |
| [`STARTUP.md`](STARTUP.md) | how a program starts and ends: the file, the first instruction, the stack, the slots, exit codes |
| [`SERVICES.md`](SERVICES.md) | the service protocols with their own versions: `svc` (init), `net` (netd), `time` |
| [`SDK.md`](SDK.md) | building a program outside the repository with `sdk/` (`deso-build.sh`, the template) and putting it on `/disk/bin` |
| [`sdk/compat/abi-1.0`](../../sdk/compat/abi-1.0) + `.lock` | the SDK of ABI 1.0 frozen with a program written against it – built and run on every later system (SDK TEST 2/3); never edited, guarded by its lock |
| [`tools/abigen.py`](../../tools/abigen.py) | checks the description, generates the three files, guards the locks; Python 3 standard library only |

Never edit a generated file – change `abi/abi.toml` and run `python3 tools/abigen.py`.

## ABI 1.5 – repairing an installed system (v0.95.4)

ABI 1.5 = ABI 1.4 with one addition – an older program runs unchanged. New, heard only from the sealed `/bin/desoinstall` like the
three below:

- **`SYSCTL_INSTALL_REPAIR_CHECK`** (23) – `arg` = a disk number + 1: every check of that disk for a repair of its start; "DeSo boot"
  is then at `/target` for this process, to read. `SYSCTL_INSTALL_BEGIN` and `SYSCTL_INSTALL_END` after it write "DeSo boot" alone; "DeSo
  system" is neither held nor given any write.

The text of both checks has a new line `running <version> <build time>` – the kernel that did the checks. `SYSCTL_BOOT_UPDATE_BEGIN` and
`_END` (ABI 1.3) are now heard only from the sealed `/bin/desoupdate`; anyone else gets `ERROR_ACCESS_DENIED`, also with the SYSCTL
handle. On `/esp` a program gets `ERROR_READ_ONLY` for every change. Programs built with today's `desolib` carry the note
1.5 – a 1.4 system refuses them with `ERROR_ABI`. Tests: RECOVERY TEST (`tests/recovery-test.sh`), UPDATE TEST, abiprobe (the gate).

## ABI 1.4 – installation (v0.95.3)

ABI 1.4 = ABI 1.3 with additions only – an older program runs unchanged. New: three `SYS_SYSCTL` actions, heard only from
a process the kernel started from the sealed `/bin/desoinstall` (anyone else, also with the SYSCTL handle:
`ERROR_ACCESS_DENIED`; docs/ARCHITECTURE.md "Installing"):

- **`SYSCTL_INSTALL_CHECK`** (20) – `arg` 0: the internal disks, one line each; otherwise a disk number + 1: every check of
  that disk, what is on its two DeSo partitions now – nothing is changed;
- **`SYSCTL_INSTALL_BEGIN`** (21, the same `arg`) – only from the process that checked this disk: both partitions held for it
  alone, the old boot state invalidated, both formatted; the text says where "DeSo boot" is mounted for this process
  (`target /target`);
- **`SYSCTL_INSTALL_END`** (22) – the files are there: the valid boot state written, everything let go.

The hold ends with the process. `SYS_SYSCTL` may now also answer `ERROR_BUSY` (another installation, a partition in use).
Tests: INSTALL TEST
(`tests/install-test.sh`), abiprobe (the gate).

## ABI 1.3 – A/B start (v0.95)

ABI 1.3 = ABI 1.2 with additions only – a 1.0, 1.1 or 1.2 program runs unchanged. New: three `SYS_SYSCTL` actions
(only with the SYSCTL handle, docs/ARCHITECTURE.md "A/B start"):

- **`SYSCTL_BOOT_OK`** (17) – only init (anyone else: `ERROR_ACCESS_DENIED`): the trial slot started well and becomes
  the active one. On a start that is not A/B, or when there is nothing to confirm, it does nothing and returns 0;
- **`SYSCTL_BOOT_UPDATE_BEGIN`** (18) – the other slot is about to be written: marked "being written" in the state (never
  started until it is finished), the text says which (`slot B`). The update belongs to the calling process until END or its
  end; another BEGIN meanwhile: `ERROR_ACCESS_DENIED`;
- **`SYSCTL_BOOT_UPDATE_END`** (19, `arg` = that slot: 1 A, 2 B) – written and checked: it is tried at the next start
  (only from the process that began: `ERROR_ACCESS_DENIED` otherwise).

`SYS_SYSCTL` may now also answer `ERROR_IO` (the state cannot be read or written where it must lie) and
`ERROR_NOT_SUPPORTED` (not an A/B start – nothing to update). Programs built with today's `desolib` carry the note
1.3 – a 1.2 system refuses them with `ERROR_ABI`; programs built for 1.0, 1.1 and 1.2 run on 1.3. Tests: UPDATE TEST
(`tests/update-test.sh`), abiprobe (the gate).

## ABI 1.2 – rename (v0.94)

ABI 1.2 = ABI 1.1 with additions only – a 1.0 or 1.1 program runs unchanged. New:

- **`SYS_RENAME`** (65: `from`, `from_len`, `to`, `to_len`) – moves / renames a file or a directory in one step on the
  same file system; a path call (refused in the file sandbox). On DeSoFS one transaction: an existing file at `to` –
  or an empty directory, for a directory – is replaced in that same transaction, so after a power loss there is the old
  name or the new one, never neither;
- **`SYS_RENAMEAT`** (66: `from_dir`, `from`, `from_len`, `to_dir`, `to`, `to_len`) – the same inside two directory
  handles (both need `WRITE`; the paths are relative and never climb above their handle, as `openat`) – for a program
  in the file sandbox;
- **`ERROR_NOT_SUPPORTED`** (-95, Unix `EOPNOTSUPP`) – the file system cannot do it: rename on FAT32 or the RAM file
  system (`/`), or across two file systems. A program treats it as a system before 1.2 (`ERROR_NOT_IMPLEMENTED`):
  it falls back (`mv` copies and removes). `ERROR_NOT_IMPLEMENTED` keeps its one meaning – "no such call";
- in `desolib`: `rename`, `renameat`, and **`write_atomic` / `write_atomic_at`** (with `_report` variants) – a file
  replaced so that a power loss leaves the old contents or the new, whole (below, "What is on disk when a call
  returns").

| rename | DeSoFS | error | code |
|---|---|---|---|
| a file to a new name (same or another directory) | moved, one transaction | – | 0 |
| a file onto an existing file | replaced: the target goes in the **same** transaction | – | 0 |
| a file onto an existing directory | refused | `IsADirectory` | `ERROR_IS_DIRECTORY` |
| a directory onto an existing file | refused | `NotADirectory` | `ERROR_NOT_DIRECTORY` |
| a directory onto an empty directory | replaced (the empty target goes in the same transaction) | – | 0 |
| a directory onto a non-empty directory | refused | `NotEmpty` | `ERROR_NOT_EMPTY` |
| a directory into itself or below | refused (the parent chain is checked) | `InvalidName` | `ERROR_INVALID_ARGUMENT` |
| a name onto itself (the same node) | nothing, success | – | 0 |
| no source / no target directory | refused | `NotFound` | `ERROR_NOT_FOUND` |
| a mount point or `/` | refused | `Busy` | `ERROR_BUSY` |
| two file systems, ramfs, FAT32 | refused | `Unsupported` | `ERROR_NOT_SUPPORTED` |
| a sealed node, `/.deso` | refused | `Immutable` / `Reserved` | `ERROR_NOT_PERMITTED` |
| a read-only volume | refused | `ReadOnly` | `ERROR_READ_ONLY` |
| no space for the transaction | refused, nothing changed | `NoSpace` | `ERROR_NO_SPACE` |

`Busy` and `Unsupported` are mapped by the two new calls themselves; the older calls keep `ERROR_IO` for them (their
codes are in the 1.0 / 1.1 locks). A rename may use the volume's reserve (it frees space), so on DeSoFS it runs out of
space only on a volume full to the last blocks. Tests: FILE TEST 10 (`/bin/renametest` – every row with its code,
`renameat` with two handles and without `WRITE`, a sandboxed child, `write_atomic`, `mv`), DESOFS TEST 33–36 (power
loss), abiprobe ("rename on ramfs: not supported", the gate of `renameat`); the argument order of both calls is
FILE TEST's (`order = "FILE TEST: renametest"` – abiprobe runs on the RAM file system, where no rename succeeds).

Programs built with the `desolib` of ABI 1.2 carry the note 1.2 – a 1.1 system refuses them with `ERROR_ABI` ("needs DeSo OS
ABI 1.2, this system 1.1"); programs built for 1.0 and 1.1 run on 1.2.

## What is on disk when a call returns

| file system | after an operation returns | power loss during one | rename | `write_atomic` |
|---|---|---|---|---|
| **DeSoFS** | every operation is one transaction committed before it returns (blocks, flush, superblock, flush; `sync` does nothing) | the state before or after the operation, never between | yes, one transaction | **atomic replace** |
| **FAT32** | file and directory data written at once; FAT sectors buffered and written at the end of the operation; the device flushed only by `sync` | an in-between state is possible (e.g. a directory entry without its FAT chain) – FAT32 has no journal | **no** (`ERROR_NOT_SUPPORTED`) | **refused** |
| **ramfs** (`/`) | memory only | nothing is left after a restart | **no** | **refused** |

One `write` writes at most 64 KiB (`MAX_IO`, a short write); `desolib` writes more in a loop – each call is its own
transaction, so a plain write of a large file can be cut short by a power loss.  `write_atomic(path, data)` writes a
temporary file `.~<16 hex digits>.dsotmp` in the target's directory and renames it over the target in one transaction;
on FAT32 and ramfs the rename is refused, the temporary file removed and `ERROR_NOT_SUPPORTED` returned with the target
untouched (no silent fallback to a plain write). The error is always the first one (creating, writing or renaming the
temporary file) – never the removal's after it; `write_atomic_report` also says whether a temporary file was left (its
removal failed too, e.g. on a volume that turned read-only). Such files are removed when the volume is next mounted
read-write (the name is reserved – [FORMAT.md](../desofs/FORMAT.md)) – down to 64 directory levels below the volume's
root: in a deeper directory the temporary file stays until it is removed or the directory moved up.

## ABI 1.1 – the first minor (v0.86)

ABI 1.1 = ABI 1.0 with additions only – every 1.0 entry is the same, a 1.0 program runs unchanged. New:

- **the screen for the GUI**: the handle kind `KIND_SCREEN` (14) and three calls – `SYS_SCREEN_INFO` (62: the screen's
  size, format, flags), `SYS_SCREEN_PRESENT` (63: copy a rectangle of the window service's own buffer to the screen –
  only while the GUI is shown), `SYS_SCREEN_EVENT` (64: the next GUI input event, 16 bytes); `wait_many` takes a SCREEN
  handle with `W_READABLE`;
- the constants `SCREEN_*` (the screen record, its flags, the present result) and `GUI_*` (the input event: its length,
  kinds, flags); the slots `SCREEN` (8 – init's root) and `GUI_SCREEN` (9 – the window service's copy);
- `input_inject` takes a third kind of event, mouse movement (`[3, buttons, 0, 0, dx (i16), dy (i16)]`; a 1.0 system
  refuses it with `ERROR_INVALID_ARGUMENT`) – `desolib::motion_event`.

Programs built with today's `desolib` carry the note 1.1 – a 1.0 system refuses them with `ERROR_ABI` ("needs DeSo OS
ABI 1.1, this system 1.0"); programs built for 1.0 (and the frozen SDK of 1.0) run on 1.1.

## What ABI 1.0 is

- **System calls**: number in `rax`, arguments in `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9`, the instruction `syscall`;
  the result in `rax` as i64 – `>= 0` a value, `< 0` an `ERROR_*` code. Numbers 0–61; 21 is reserved (a call removed
  before ABI 1.0 – it gives `ERROR_NOT_IMPLEMENTED` and is never used again), and so is every number past the table.
- **The rights gate**: every handle argument is checked before the call runs – a handle that does not exist or is of
  the wrong kind gives `ERROR_INVALID_HANDLE`, a missing right `ERROR_ACCESS_DENIED`. Which arguments are handles, of
  which kinds, and which rights they need is part of the ABI (the `handles` of each call).
- **Errors**: the `ERROR_*` values, the same in the kernel and in programs (Unix numbers, DeSo OS names; DeSo-only codes
  from -200: `ERROR_ABI` – the program needs an ABI the system does not give). The errors listed for a call are the
  ones ABI 1.0 documents; a program treats any other negative value as a failure too.
- **Handles**: the kinds (`KIND_*`, what `handle_info` returns in bits 32–63) and the rights (`R_*`, bits 0–31).
- **Constants**: open, mapping, seek, spawn, wait, channel and `wait_many` flags; the slots a program finds its handles in;
  `sysctl` operations; limits (`MSG_MAX`, `GETRANDOM_MAX`, …).
- **The loader's limits** (`lib = false` – not constants for programs, but promised): a program is loaded only in
  `[USER_LOAD_MIN, USER_LOAD_MAX]` = `[0x100000, 0xFFF80000000]` – below its largest heap (`BRK_MAX` above the image)
  and a 1 GiB gap before the `mmap` area (`MMAP_BASE`), so a program anywhere in the range never meets its heap,
  `mmap` or stack; a program file at most `MAX_PROGRAM_FILE` (8 MiB), all segments together at most `MAX_IMAGE`
  (64 MiB); at most `MAX_ARGS` (32) arguments and `MAX_ARG_BYTES` (4096) bytes of them; the stack at `USER_STACK_TOP`,
  16 KiB at the start, growing to `STACK_MAX` (8 MiB). The whole start contract (registers, stack layout, slots, exit
  codes): [STARTUP.md](STARTUP.md).

Service protocols (the service manager, the network, time) are not part of the ABI number: each has its own version
and the same rule – only additions within a major ([SERVICES.md](SERVICES.md)).

## The program library and the ABI note

Every program links to **`desolib`** (`sdk/desolib`, one crate): modules `sys` (the raw system call, start and end,
processes, memory, keys, the heap, output), `errors`, `handles`, `fs` (rename and `write_atomic`: ABI 1.2), `chan`,
`svc`, `net`, `time`, `dev`, `screen` (ABI 1.1), and
`abi` – the constants, generated from `abi/abi.toml`; everything is also at the crate root (`deso::open`,
`deso::ERROR_NOT_FOUND`). The library defines no constant of its own (the host test refuses one). `unstable`
(`--cfg feature="unstable"`) promises nothing and is empty in 1.0, 1.1, 1.2 and 1.3.

The library puts **an ABI note** into every program, and `sdk/desolib/link.ld` gives it its own `PT_NOTE` header (in
the read-only segment; `strip` keeps it):

| Field | Value |
|---|---|
| `namesz`, `descsz`, `type` | 5, 8, 1 (`NT_DESO_ABI`) – little-endian u32 |
| name | `DeSo\0` + 3 bytes of padding |
| description | u16 major, u16 minor, u32 flags (0 in 1.0) |

The kernel reads it from the program headers alone, before anything is mapped:

| The program has | Result |
|---|---|
| no `DeSo` note of type 1 | a program from before ABI 1.0 – runs as 1.0 |
| exactly one valid note, the same major, minor ≤ the system's | runs |
| a newer minor / another major | refused: `ERROR_ABI`, "needs DeSo OS ABI 1.6, this system 1.5" |
| flags ≠ 0 | refused (`ERROR_ABI`) |
| the note twice (also in two `PT_NOTE`s) | refused (`ERROR_ABI`) |
| a damaged note – ours or another owner's: a length past its `PT_NOTE`, bytes left over, our note with `descsz` ≠ 8 | refused (`ERROR_ABI`) |
| a name that starts with `DeSo` but is not exactly `DeSo\0` with zero padding (no NUL, `DeSoX`, junk in the padding, a longer name) – the owner `DeSo` is reserved | refused (`ERROR_ABI`) |
| a `DeSo` note of another type (kept for later versions) | skipped, its shape checked |
| a `PT_NOTE` outside the file, with an overflowing offset + size, misaligned, over 4 KiB, on the ELF or program headers, overlapping another `PT_NOTE`; more than 4 of them | refused (`ERROR_ABI`) |

A parse error is never "no note". A changed letter of the owner (`DeSx\0`) cannot be told from another owner's note –
that is damage inside the file, which only a signature catches (packages, v0.82). Notes of other owners (a GNU build-id) are skipped but checked the same way; the
order of headers and sections in the file does not matter. The loader also refuses overlapping `PT_LOAD` segments.
`ver` shows the ABI the system gives.

## The rules

1. **Within one major version only add.** Nothing is renumbered, changed or removed: not a number, an argument (its
   position, name or type), a right, a constant's type or value, whether a call names a path. A call that should go
   becomes `status = "deprecated"` and keeps working until the next major version.
2. **Every addition is a new minor version.** The new entry gets `since = "1.5"` (the next minor), `[abi] version`
   becomes `"1.5"`, and `python3 tools/abigen.py --new-lock` writes `abi/abi-1.5.lock`. The ABI version is not the
   DeSo OS version.
3. **Locks are never rewritten.** `--new-lock` refuses an existing lock and refuses to write a new one while an older
   lock fails – a lock update can never approve a break. Every lock is checked on every test run.
4. **Every stable entry is tested** or names where it is checked: `test_class` – `normal` (a known result), `stateful`
   (state set up and cleaned), `blocking` (a controlled event: another process, a time limit), `hardware` (a particular
   device – the test set that has it, e.g. USB TEST), `terminal` (ends the process – a child process) – and `test`,
   where: a list of references the host test checks really exist – `abiprobe:gate` (the call has a rights row),
   `abiprobe:<probe label>` (that label is in `user/tests/abiprobe.rs`), `<SUITE> TEST` (a kernel suite prints it) or
   `<SUITE> TEST: <program>` (the suite runs the program, and the program calls the function). A name that points
   nowhere fails the run.
   A call with 2 or more arguments also says where **the order of its arguments** is tested (`order`): `abiprobe` (a
   case with values chosen so that swapping any two arguments changes the result – a pointer where a length or handle
   belongs, a length longer than the data, a handle number that does not exist), `<SUITE> TEST: <program>` (calls
   that need a privileged handle: the program uses them with real values and fails otherwise) or `none: <why>`.
5. `status = "unstable"` entries never go into a lock and promise nothing.
6. **Every call has a kernel heap class** (`heap`; `heap_max` in KiB, a multiple of 16) – what the kernel heap gate
   does with it (`kernel/userspace/heapgate.rs`, [ARCHITECTURE](../ARCHITECTURE.md#kernel-heap)):

   | `heap` | Meaning | Rules the host test checks |
   |---|---|---|
   | `gated` | reserves `heap_max` before it works; refused = `ERROR_OUT_OF_MEMORY`, nothing done | `heap_max`; `ERROR_OUT_OF_MEMORY` in `errors` – except `brk`, which reports a refusal as an unchanged end of the heap (its result is an address) and lists no such error |
   | `bounded` | always works (close, wait, kill, munmap, seek...); holds at most `heap_max`, nothing while off the CPU | `heap_max`; all of them at once – 16 CPUs × the largest `heap_max` (16 KiB) + 1024 processes × 1 KiB – at most 4 MiB, half the kernel reserve |
   | `none` | allocates nothing | no `heap_max` |
   | `split` | the kernel picks per argument: `sysctl` by action, `unlink` / `unlinkat` by file system | only these three calls; `ERROR_OUT_OF_MEMORY` in `errors` |

   The class is not in the locks (a call may move between classes within a major version, as `brk` and `time_set`
   did); `docs/abi/SYSCALLS.md` has it in the "Heap" column.

A broken rule is reported in plain words:

```
ABI BREAK: SYS_READ argument 1: lock 'buf:ptr_out', now 'len:len'
ABI BREAK: ERROR_INVALID_HANDLE value: lock '-9', now '-6'
ABI ADD WITHOUT VERSION: SEEK_DATA (since 1.0, but not in lock 1.0 - a new entry needs the next minor and its lock)
ABI 1.0 lock: FAILED (1 changes)
```

## Adding a system call (example)

1. The kernel: the call in `kernel/userspace/syscalls.rs` (a new number = the next free one), its row in
   `kernel/userspace/sysrights.rs`.
2. `abi/abi.toml`: a `[[syscall]]` with `since = "1.5"` (the next minor), its arguments, errors, `handles` (the same as the row),
   `test_class`, `test`, `order` and `heap` (+ `heap_max` – measured: `tests/memcal.sh`, `[MEM-CAL]` held × 1.5);
   `[abi] version = "1.5"`.
3. `python3 tools/abigen.py` (the generated files), `python3 tools/abigen.py --new-lock` (`abi/abi-1.5.lock`).
4. The library wrapper in the fitting module of `sdk/desolib/src/` and a probe in `user/tests/abiprobe.rs` (with an
   argument-order case `p.order("SYS_...", ...)` for 2 or more arguments – or, when no call can succeed on the RAM file
   system abiprobe runs on, `order = "<SUITE> TEST: <program>"`, as `SYS_RENAME` in 1.2).
5. `tests/test.sh` – the host checks and ABI TEST must pass.

## Tests

`tests/test.sh` runs `python3 tools/abigen.py --test` on the host before it builds anything (`logs/test-abi.log`):

| | What |
|---|---|
| 1 locks | every `abi/abi-*.lock` is intact (each line's SHA-256 and the total) and matches the description – the human diff above on any difference; every frozen SDK `sdk/compat/abi-X.Y` equals its `sdk/compat/abi-X.Y.lock` file by file (`COMPAT CHANGED / ADDED / REMOVED: …`) |
| 2 description | `abi.toml` is complete: no holes in the numbers, every argument typed, handle arguments match the rights rows, errors are `ERROR_*` constants, every stable entry has a test, every call with 2 or more arguments says where its argument order is tested, no value outside its type; every call has a heap class by rule 6 and the `bounded` sum is at most 4 MiB |
| 3 generator | two runs give the same bytes, and they are the files in the tree |
| 4 code = description | the syscall numbers in `kernel/userspace/syscalls.rs`; the argument registers each dispatch arm reads = the number of arguments; `desolib` defines no constant by hand (only the generated `abi.rs`) and re-exports `abi`; every test and order reference points at something that exists (probe label, suite, a program the suite runs that calls the function, a `p.order` case); the package format's `SYSTEM_ABI` (`tools/desopkg.py`, `user/lib/pkgfmt.rs` – which programs a package may carry) = `abi.toml`'s version |
| 5 mutations | 36 changes, each must be caught: renumbered call, arguments swapped, argument type changed / added, right changed, error value changed, entry removed, added without a new minor, added as the next minor (1.5) without its lock, a line of the 1.1 lock edited, an entry of 1.1 renumbered, a hole in the numbers, an entry without a test, a test that does not exist, a suite that does not exist, a suite that does not run the program, a program that does not call the function, a 2-argument call without `order`, an order case missing in abiprobe, a lock line edited / removed, a generated file edited, a constant copied by hand into the library, a library constant not described, the library not re-exporting `abi`, the kernel renumbered, the kernel reading another argument, a file of the frozen SDK or its program edited, its lock edited, a `gated` call without `ERROR_OUT_OF_MEMORY`, a call without `heap`, a `none` call with `heap_max`, a `bounded` quota that puts the sum over 4 MiB, `SYSTEM_ABI` of the package tool / library left on the old ABI |

ABI TEST in QEMU is the kernel's half: `1/3` the kernel's rights table (`sysinfo rights`) byte for byte, the table's size,
the reserved numbers without a row, every syscall number and constant value through its kernel path, and the kernel's
gate itself (`sysrights::check_with`) on every handle argument of every row in turn – the others valid, this one
missing or of a wrong kind (`ERROR_INVALID_HANDLE`), short of each right it needs or of a condition's right
(`ERROR_ACCESS_DENIED`), all valid (passes): every handle argument of every row (38 in 1.2); and the generated heap
table (`HEAP_CLASS`, `HEAP_MAX_KIB`) keeps rule 6 and the `bounded` sum – the kernel's own check at start; `2/3` `/bin/abiprobe` – built on the
generated constants, it puts a handle that does not exist into the first handle argument of every row
(`ERROR_INVALID_HANDLE` – the later handles of a row, e.g. `SYS_BLK_ATTACH`'s channel and buffer, are reached only with
real handles before them, which a program cannot get, so 1/3 does them), uses a handle without rights
(`ERROR_ACCESS_DENIED`), the reserved numbers (`ERROR_NOT_IMPLEMENTED`), bad pointers (`ERROR_INVALID_ADDRESS`), the
ordinary calls with known results, a child that exits with 7, and the argument order of the 32 calls `abi.toml` gives
to it – the kernel checks every one printed "abiprobe: order ok" and that abiprobe left none of its directories behind
(it removes them before and after its cases, whatever they gave); `3/3` the ABI note – every `/bin` program carries
this system's ABI (1.5), 33 hand-built ELF files (every row of the table above, 1.0 and this system's minor, the note at
the end of the file and before the code, between foreign notes), overlapping segments, and through `exec`: a 1.0
program, one of this system's minor and one without a note run, one of the next minor (1.5) is refused with
`ERROR_ABI` and the reason.

The screen calls of ABI 1.1 have SCREEN TEST (`/bin/screentest` through the real init – the handle, drawing, the
console / GUI switch, the input queue). The rest of ABI 1.0 has its own suites: STARTUP TEST – the start contract ([STARTUP.md](STARTUP.md)); SERVICES TEST –
the service protocols' versions ([SERVICES.md](SERVICES.md)); `tests/sdk-test.sh` – the SDK outside the repository
and the frozen SDK of ABI 1.0 built and run on today's system (SDK TEST 1/3 and 2/3, [SDK.md](SDK.md); 3/3 is the window template).

## Compared with other systems

| | What is stable | How it is guarded |
|---|---|---|
| Linux | the system calls ("we do not break user space") + glibc | review; per-architecture syscall tables; glibc symbol versions |
| Windows | the Win32 libraries; system call numbers change between builds | the libraries are the contract |
| Redox | relibc; the kernel's ABI still moves | – |
| **DeSo OS** | system calls, handles and rights, constants, loader limits, the start contract (ABI 1.0); service protocols with their own versions | one description, generated files, locks with SHA-256, mutations, the kernel and a program tested against the description, the frozen 1.0 SDK built and run every time |
