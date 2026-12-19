# kernel/fs/desofs – DeSoFS code

The DeSoFS file system in the kernel. What DeSoFS is: `docs/desofs/README.md`; the on-disk format:
`docs/desofs/FORMAT.md`.

| File | Responsibility |
|---|---|
| `layout.rs` | on-disk structures (superblock, pointer, block header, root entries, nodes, directory blocks) and their checks – start here |
| `mod.rs` | reading a volume without writing: the walk over both superblocks, the mount decision (read-write / read-only / refused), `probe` (`desofs info`), snapshot usage |
| `vol.rs` | a mounted volume (`Volume`, the VFS `FileSystem`): copy-on-write transactions, the commit, files, directories, rename, snapshots |
| `format.rs` | `desofs format` |
| `check.rs` | `desofs check` and `desofs repair` |
| `cache.rs` | the block cache of a volume: key (address, checksum), Clock, one global memory budget |
| `temp.rs` | `write_atomic`'s reserved temporary names (`.~<16 hex>.dsotmp`) and their cleanup at a read-write mount: a walk over every directory, batches of at most 32 removals per transaction (`Volume::remove_batch`), resumable after a power loss; `after_mount` (called by `fs::mount_disk` and `desofs mount`), `count` (`desofs info`) |
| `restart.rs` | RESTART TEST – data on `/disk` across a real restart, `[RESULT-FS]` and `[RESULT-FS-PROF]` (where the time goes) |
| `test*.rs` | DESOFS TEST 1–36 (built only with `--cfg selftest`): `test.rs` reading and the step list, `test_write.rs` writing, `test_crash.rs` power loss, `test_check.rs` check / repair / mounting, `test_snap.rs` snapshots, `test_cache.rs` the block cache, `test_atomic.rs` write_atomic through power loss (the three modes of `test_crash.rs`) and the cleanup of its temporary files; `test_lkg.rs` – the last known good time's record on a volume and power loss during its save (run by LKG TEST) |

The `desofs` commands themselves live in the kernel shell (`kernel/shell.rs`, `cmd_desofs`, `cmd_snapshot`); the
user shell reaches them through the `sysctl` syscall.
