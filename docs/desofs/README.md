# DeSoFS

DeSo OS's own file system: copy-on-write (a block is never overwritten in place), the SHA-256 of every block stored in
its parent's pointer, two superblocks, every operation committed to the disk before it returns, snapshots of the whole
volume. Format 1 is closed – `FORMAT.md` describes it byte by byte.

What it can do (details and design in `../ARCHITECTURE.md`, section "DeSoFS"):

- `desofs format` / `mount` / `unmount` – disk 0 is mounted at `/disk` at start, other disks at `/desofs`;
- a block cache: verified blocks kept between operations, every hit checked by its SHA-256 again (`desofs check`
  always reads the disk);
- `desofs ramdisk <MiB>` – a disk in memory to format (real hardware: the computer's disks stay read-only);
- `desofs check` – every block's checksum, directories and relations, with progress as it goes (`... N %`), stopped by
  Ctrl+C or `kill` (nothing written), without the Big Kernel Lock; the disk is claimed meanwhile (no mount, format,
  repair or other write); `desofs repair` – back to the other superblock's whole state when one tree is damaged;
- volumes up to 64 GiB (format 1, until 1.0 – `FORMAT.md` §9);
- `desofs snapshot create / list / mount / delete / restore` – up to 31 snapshots, nothing copied when one is made;
- power loss at any moment leaves the state before or after the last operation – never a mix;
- `rename` (`SYS_RENAME` / `SYS_RENAMEAT`, ABI 1.2) in one transaction – a file replaced at its target in the same
  commit; `write_atomic` (`desolib`) replaces a whole file atomically through a temporary file `.~<16 hex>.dsotmp`,
  and a read-write mount removes such files left by a power loss, in batches of 32, down to 64 directory levels,
  with memory known in advance (the name is reserved – `FORMAT.md` §8);
- `/.deso` at the root of a volume belongs to the system: on the system volume (`/disk`) it holds the last known
  good time (`../time/LKG.md`); the VFS refuses every change there by programs and by the shell's file commands –
  only the kernel writes it. It is an ordinary directory in the format (nothing in `FORMAT.md` changes).

Where things are:

| Path | What |
|---|---|
| `kernel/fs/desofs/` | the code (map in its `README.md`) |
| `tests/mkdesofs.py` | an independent implementation in Python: the reference image the kernel tests read; `--format` = `tools/mkdesofs.py` with a fixed uuid / time |
| `tools/mkdesofs.py` | the production formatter on the host (an empty volume, chapter 14 – the kernel's `desofs format` byte for byte; random uuid, the current time, ≤ 64 GiB); `tools/mkusb.py` uses it for partition 2 of `make-usb.sh --with-disk` |
| `FORMAT.md` | the on-disk format |

Tests: DESOFS TEST 1–38 (reading, writing, power loss, check / repair, snapshots, the block cache, write_atomic
through power loss, the cleanup of its temporary files, the name and node cache, check in pieces), FILE TEST 10 (`/bin/renametest`: rename, renameat,
write_atomic, mv through real syscalls), FILE TEST 11 (`/bin/dsfstest checkkill`: a check read line by line from a
program and killed), CLOCK HOST TEST 7/7 (the disk claim under loom), RESTART TEST (data on `/disk` after a real restart, a temporary file removed
at that mount, the last known good time read back, `[RESULT-FS]` speed figures), INIT TEST 9
(`desofs` through the user shell), LKG TEST (the LKG record on a volume, power loss during its save, `/.deso`
protected).
