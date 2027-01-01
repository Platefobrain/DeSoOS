#!/usr/bin/env python3
# The disks of INSTALL TEST (tests/install-test.sh): an NVMe disk of a computer with other systems on
# it, always the same layout (sectors of 512 B, sparse files):
#
#   1  "EFI system partition"  somebody else's ESP, FAT32 with EFI/OTHER/BOOT.EFI
#   2  "Linux"                 somebody else's data
#   3  "DeSo boot"             512 MiB, type EFI System
#   4  "DeSo system"           128 MiB, its own type
#   5  "After"                 somebody else's data, 1 MiB after "DeSo system"; the gaps hold a pattern
#
#   installdisk.py make IMG [WHAT...]   what is different:
#     content of the DeSo partitions (default: zeros)
#       junk       bytes that are no file system in both     desofs      a DeSoFS in "DeSo system"
#       foreignfile  a FAT32 with somebody else's file in "DeSo boot"
#     the table
#       overlap / overlapforeign   "After" over the end of "DeSo system" / "Linux" over the ESP
#       overtable  a partition that covers the partition table      badentry    one that ends before it starts
#       dupguid    a GUID twice     otherbackup   the backup table differs (its checksums are right)
#       badbackup  the backup header damaged
#       noboot nosystem   the partition is not in the table        wrongname   "DeSo boot" has another name
#       wrongtype  "DeSo boot" is of type Linux        smallboot   "DeSo boot" has 256 MiB
#       twoboot    "After" is also a "DeSo boot"
#       onlysystem only a "DeSo system" partition (a second disk)
#   installdisk.py table IMG WHAT       only the table of an existing disk, written again
#   installdisk.py others IMG           SHA-256 of everything but the two DeSo partitions
#   installdisk.py sector PLACE         a sector for a read error: gpt, boot or system
#   installdisk.py part IMG boot|system SHA-256 of that partition
#   installdisk.py harm IMG WHAT...     damage to an installed disk (RECOVERY TEST):
#       state      both copies of STATE        slots     one byte of both slots
#       selector   the first sector of the selector          sigA    slot A's signature
#       bootsector the FAT32 boot sector and its copy zeroed      dirs   /EFI starts outside the volume
#       foreign    somebody else's file in the root of "DeSo boot"
#       sbnew sbold  the newer / the older superblock of the DeSoFS     sbversion sbincompat sbro   both superblocks of a newer format
#       newer older      slot A's kernel says version 9.9.9 / 0.1.0 (signed again with the test key)
#   installdisk.py stick IMG            SHA-256 of a stick without its "DeSo system" (that is its /disk)
#   installdisk.py nosystem IMG         a stick's "DeSo system" taken out of its table (made without --with-disk)
#   installdisk.py trace LOG NSIDS firmware|any|none|boot|system|both [stopped|shutdown=N|unflushed=N]
#       what QEMU's own trace says the system sent to its NVMe disks: only reads, writes and flushes; every
#       write in the first of NSIDS, whole inside that partition (either of the two).  How it must end: the
#       controller stopped and no command after that; or a flush after the last write, then N shutdown
#       notifications, and no command after the first of them (unflushed: a program wrote past the file
#       systems, its last write may have no flush).
#       The kernel begins where a controller is stopped and started anew: that must be there, or – for
#       `firmware`, a start that is to end before the kernel – must not.  The commands before it are only
#       counted, but the writes: only in "DeSo boot" (the selector marks a trial in STATE) or in the GPT (the
#       firmware repairs a damaged copy by itself).
#       The trace does not say which controller an event belongs to; commands are told apart by the
#       namespace, and the rules about the end hold for all disks together.
#   installdisk.py trace-test
#       made-up traces, good and bad: each must be judged as it says
#   installdisk.py version EFI OUT x.y.z      a kernel file that says another version (not signed)
import hashlib
import os
import re
import struct
import sys
import time
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))
import desopkg  # noqa: E402
import mkab  # noqa: E402
import mkdesofs  # noqa: E402
import mkusb  # noqa: E402

MIB = 2048  # sectors
LINUX = "0FC63DAF-8483-4772-8E79-3D69D8477DE4"
PARTS = {
    "esp": (1 * MIB, 260 * MIB),
    "linux": (262 * MIB, 40 * MIB),
    "boot": (302 * MIB, 512 * MIB),
    "system": (814 * MIB, 128 * MIB),
    "after": (943 * MIB, 20 * MIB),
}
SIZE_MIB = 966
SECTOR = 512
FIRST, LAST = 34, SIZE_MIB * MIB - 34


def pattern(name, n):
    seed = hashlib.sha256(name.encode()).digest()
    return (seed * (n // 32 + 1))[:n]


def table(what):
    """[(type, name, first, last)] and the usable range."""
    def row(kind, name, part):
        s, n = PARTS[part]
        return [kind, name, s, s + n - 1]

    rows = {
        "esp": row(mkusb.ESP_TYPE, "EFI system partition", "esp"),
        "linux": row(LINUX, "Linux", "linux"),
        "boot": row(mkusb.ESP_TYPE, "DeSo boot", "boot"),
        "system": row(mkusb.DESO_SYSTEM, "DeSo system", "system"),
        "after": row(LINUX, "After", "after"),
    }
    guid = {k: hashlib.sha256(b"partition " + k.encode()).digest()[:16] for k in rows}
    usable = (FIRST, LAST)
    if "overlap" in what:
        rows["after"][2] = PARTS["system"][0] + PARTS["system"][1] - 8
    if "overlapforeign" in what:
        rows["linux"][2] = PARTS["esp"][0] + PARTS["esp"][1] - 1
    if "overtable" in what:
        rows["linux"][2:] = [10, 2047]
        usable = (6, LAST)
    if "badentry" in what:
        rows["after"][3] = rows["after"][2] - 5
    if "dupguid" in what:
        guid["after"] = guid["linux"]
    if "noboot" in what:
        del rows["boot"]
    if "nosystem" in what:
        del rows["system"]
    if "wrongname" in what:
        rows["boot"][1] = "deso boot"
    if "wrongtype" in what:
        rows["boot"][0] = LINUX
    if "smallboot" in what:
        rows["boot"][3] = rows["boot"][2] + 256 * MIB - 1
    if "twoboot" in what:
        rows["after"][0], rows["after"][1] = mkusb.ESP_TYPE, "DeSo boot"
    if "onlysystem" in what:
        rows = {"system": rows["system"]}
        guid["system"] = hashlib.sha256(b"another disk").digest()[:16]
    b = b"".join(mkusb.gpt_entry(k, guid[r], lo, hi, name) for r, (k, name, lo, hi) in rows.items())
    return b.ljust(mkusb.ENTRIES * mkusb.ENTRY_SIZE, b"\0"), usable


def write_table(t, what):
    total = t.size // SECTOR
    tab, (lo, hi) = table(what)
    other = table(["wrongname"])[0] if "otherbackup" in what else tab
    disk = hashlib.sha256(b"disk" + b"".join(w.encode() for w in what if w == "onlysystem")).digest()[:16]
    mbr = mkusb.gpt(total, (2048, 4095), (4096, 8191))[0][1][:SECTOR]
    n = mkusb.TABLE_SECTORS
    t.write(0, mbr + mkusb.gpt_header(1, total - 1, lo, hi, disk, 2, zlib.crc32(tab)) + tab)
    back = bytearray(other + mkusb.gpt_header(total - 1, 1, lo, hi, disk, total - 1 - n, zlib.crc32(other)))
    if "badbackup" in what:
        back[-SECTOR + 60] ^= 1
    t.write((total - 1 - n) * SECTOR, bytes(back))


def make(img, what):
    if os.path.exists(img):
        os.unlink(img)
    t = mkusb.open_image(img, SIZE_MIB, True)
    now = int(time.time())
    if "onlysystem" not in what:
        s, n = PARTS["esp"]
        fs, _ = mkab.fat32_boot({"EFI/OTHER/BOOT.EFI": pattern("other", 300000)}, n, s, now)
        t.write(s * SECTOR, fs)
        for p in ("linux", "after"):
            t.write(PARTS[p][0] * SECTOR, pattern(p, 4 << 20))
            t.write((PARTS[p][0] + PARTS[p][1]) * SECTOR - (1 << 20), pattern(p + " end", 1 << 20))
        for gap in (100, 261 * MIB, 942 * MIB, 963 * MIB):
            t.write(gap * SECTOR, pattern("gap %d" % gap, 64 << 10))
    if "junk" in what:
        for p in ("boot", "system"):
            t.write(PARTS[p][0] * SECTOR, pattern("junk " + p, 1 << 20))
    if "desofs" in what or "onlysystem" in what:
        s, n = PARTS["system"]
        mkdesofs.format_fd(t.fd, s * SECTOR, n * SECTOR // mkdesofs.BLOCK, os.urandom(16), now, "OLD")
    if "foreignfile" in what:
        s, n = PARTS["boot"]
        fs, _ = mkab.fat32_boot({"EFI/DESO/STATE": bytes(8192), "EFI/OTHER/X.EFI": b"MZ"}, n, s, now)
        t.write(s * SECTOR, fs)
    write_table(t, what)
    t.flush()


def others(img):
    """Everything outside "DeSo boot" and "DeSo system" (they lie next to each other)."""
    h = hashlib.sha256()
    lo = PARTS["boot"][0] * SECTOR
    hi = (PARTS["system"][0] + PARTS["system"][1]) * SECTOR
    with open(img, "rb") as f:
        for a, b in ((0, lo), (hi, os.path.getsize(img))):
            f.seek(a)
            while a < b:
                d = f.read(min(b - a, 4 << 20))
                h.update(d)
                a += len(d)
    return h.hexdigest()


def sector(place):
    if place == "gpt":
        return SIZE_MIB * MIB - 20  # in the backup table
    if place == "boot":
        # A sector of its FAT (after 32–39 reserved ones): the first look at a file there reads it.
        return PARTS["boot"][0] + 40
    return PARTS["system"][0] + 8  # the first superblock


def part(img, name):
    h = hashlib.sha256()
    s, n = PARTS[name]
    with open(img, "rb") as f:
        f.seek(s * SECTOR)
        left = n * SECTOR
        while left:
            d = f.read(min(left, 4 << 20))
            h.update(d)
            left -= len(d)
    return h.hexdigest()


def stick_table(t):
    """(header, entries, offset in them of the "DeSo system")"""
    h = bytearray(t.read(SECTOR, SECTOR))
    tab = bytearray(t.read(2 * SECTOR, mkusb.ENTRIES * mkusb.ENTRY_SIZE))
    kind = mkusb.gpt_entry(mkusb.DESO_SYSTEM, b"x" * 16, 1, 2, "x")[:16]
    return h, tab, next(i for i in range(0, len(tab), mkusb.ENTRY_SIZE) if tab[i:i + 16] == kind)


def stick(img):
    t = mkusb.open_image(img, 0, False)
    _, tab, at = stick_table(t)
    lo, hi = struct.unpack_from("<QQ", tab, at + 32)
    h = hashlib.sha256()
    with open(img, "rb") as f:
        h.update(f.read(lo * SECTOR))
        f.seek((hi + 1) * SECTOR)
        h.update(f.read())
    return h.hexdigest()


def nosystem(img):
    t = mkusb.open_image(img, 0, False)
    h, tab, at = stick_table(t)
    tab[at:at + mkusb.ENTRY_SIZE] = bytes(mkusb.ENTRY_SIZE)
    back = struct.unpack_from("<Q", h, 32)[0]
    b = bytearray(t.read(back * SECTOR, SECTOR))
    for head in (h, b):
        struct.pack_into("<I", head, 88, zlib.crc32(tab))
        struct.pack_into("<I", head, 16, 0)
        struct.pack_into("<I", head, 16, zlib.crc32(head[:92]))
    t.write(SECTOR, bytes(h) + bytes(tab))
    t.write(struct.unpack_from("<Q", b, 72)[0] * SECTOR, bytes(tab))
    t.write(back * SECTOR, bytes(b))
    t.flush()


def reversion(efi, version):
    """The kernel file with another version in it (common/efiver.rs), the same length."""
    hits = list(re.finditer(rb"version=\d+\.\d+\.\d+\nbuild=(\d+)\n\0+", efi))
    if len(hits) != 1:
        sys.exit("installdisk.py: %d version texts in the kernel file" % len(hits))
    m = hits[0]
    t = b"version=%s\nbuild=%s\n" % (version.encode(), m.group(1))
    return efi[:m.start()] + t.ljust(m.end() - m.start(), b"\0") + efi[m.end():]


class Boot:
    """The FAT32 of an installed "DeSo boot", to change files in place."""

    def __init__(self, t):
        self.t = t
        self.base = PARTS["boot"][0] * SECTOR
        bs = t.read(self.base, SECTOR)
        self.cl = bs[13] * SECTOR
        self.fat = self.base + struct.unpack_from("<H", bs, 14)[0] * SECTOR
        self.fatsz = struct.unpack_from("<I", bs, 36)[0] * SECTOR
        self.data = self.fat + bs[16] * self.fatsz
        self.root = struct.unpack_from("<I", bs, 44)[0]
        self.copy = struct.unpack_from("<H", bs, 50)[0]

    def chain(self, c):
        while 2 <= c < 0x0FFFFFF8:
            yield self.data + (c - 2) * self.cl
            c = struct.unpack("<I", self.t.read(self.fat + 4 * c, 4))[0] & 0x0FFFFFFF

    def find(self, path):
        """(first cluster, size)"""
        cur, size = self.root, 0
        for name in path.upper().split("/"):
            base, _, ext = name.partition(".")
            want = base.ljust(8).encode() + ext.ljust(3).encode()
            d = b"".join(self.t.read(o, self.cl) for o in self.chain(cur))
            e = next(d[i:i + 32] for i in range(0, len(d), 32) if d[i:i + 11] == want and d[i + 11] != 0x0F)
            cur = (struct.unpack_from("<H", e, 20)[0] << 16) | struct.unpack_from("<H", e, 26)[0]
            size = struct.unpack_from("<I", e, 28)[0]
        return cur, size

    def get(self, path):
        c, size = self.find(path)
        return b"".join(self.t.read(o, self.cl) for o in self.chain(c))[:size]

    def put(self, path, data):
        """The same length as before."""
        c, size = self.find(path)
        assert len(data) == size, "%s: %d bytes for %d" % (path, len(data), size)
        for k, o in enumerate(self.chain(c)):
            self.t.write(o, data[k * self.cl:(k + 1) * self.cl])


def harm(img, what):
    t = mkusb.open_image(img, 0, False)
    b = Boot(t)
    sb = [PARTS["system"][0] * SECTOR + k * 4096 for k in (1, 2)]
    for w in what:
        if w == "state":
            b.put("EFI/DESO/STATE", b"\x55" * 8192)
        elif w == "slots":
            for s in "AB":
                d = bytearray(b.get("EFI/DESO/%s.EFI" % s))
                d[len(d) // 2] ^= 1
                b.put("EFI/DESO/%s.EFI" % s, bytes(d))
        elif w == "selector":
            t.write(next(b.chain(b.find("EFI/BOOT/BOOTX64.EFI")[0])), bytes(SECTOR))
        elif w == "sigA":
            d = b.get("EFI/DESO/A.SIG")
            b.put("EFI/DESO/A.SIG", d[:-8] + b"0" * 3 + d[-5:])
        elif w == "bootsector":
            for s in (0, b.copy):
                t.write(b.base + s * SECTOR, bytes(SECTOR))
        elif w == "dirs":
            # A broken chain is not enough: some firmware reads the first cluster all the same.
            root = next(b.chain(b.root))
            d = t.read(root, b.cl)
            at = next(i for i in range(0, len(d), 32) if d[i:i + 11] == b"EFI        ")
            t.write(root + at + 20, struct.pack("<H", 0x0FFF))
            t.write(root + at + 26, struct.pack("<H", 0xFF00))
        elif w == "foreign":
            root = next(b.chain(b.root))
            d = t.read(root, b.cl)
            free = next(i for i in range(0, len(d), 32) if d[i] == 0)
            t.write(root + free, b"LETTERS TXT\x20".ljust(32, b"\0"))
        elif w in ("sbnew", "sbold"):
            at = sorted(sb, key=lambda o: struct.unpack("<Q", t.read(o + 32, 8))[0])[w == "sbnew"]
            t.write(at + 40, bytes(x ^ 0xFF for x in t.read(at + 40, 8)))
        elif w in ("sbversion", "sbincompat", "sbro"):
            for at in sb:
                d = bytearray(t.read(at, 4096))
                struct.pack_into("<I", d, {"sbversion": 8, "sbro": 68, "sbincompat": 72}[w], 2)
                t.write(at, bytes(d[:4064]) + hashlib.sha256(d[:4064]).digest())
        elif w in ("newer", "older"):
            efi = reversion(b.get("EFI/DESO/A.EFI"), "9.9.9" if w == "newer" else "0.1.0")
            key = os.path.join(ROOT, "tests", "pkg", "test-key.pem")
            old = len(b.get("EFI/DESO/A.SIG"))
            # A signature's length varies by a byte or two; the file keeps its size.
            for _ in range(200):
                sig = desopkg.sig_file("deso-test-1", desopkg.openssl_sign(key, desopkg.signed_message("p256", "deso-test-1", efi, desopkg.EFI_SIG_DOMAIN)))
                if len(sig) == old:
                    break
            b.put("EFI/DESO/A.EFI", efi)
            b.put("EFI/DESO/A.SIG", sig)
        else:
            sys.exit("installdisk.py: harm %r?" % w)
    t.flush()


def what_for(lba, n):
    """What a write before the kernel may be: the selector's mark in STATE, or the firmware's repair of a GPT."""
    if PARTS["boot"][0] <= lba and lba + n <= sum(PARTS["boot"]):
        return "DeSo boot"
    return "GPT" if lba + n <= 34 or lba >= SIZE_MIB * MIB - 33 else None


def trace(log, nsids, where, end):
    """(problem or None, summary)"""
    ids = [int(n) for n in nsids.split(",")]
    allowed = {"none": [], "firmware": [], "any": [], "both": ["boot", "system"]}.get(where, [where])
    reads = writes = flushes = seen = 0
    fw_commands = fw_writes = 0
    kernel = stopping = flushed = False  # flushed: a flush after the last write
    stopped = shut = after = 0
    for line in log:
        m = re.match(r"pci_nvme_(\w+) ?(.*)", line)
        if not m:
            continue
        what, rest = m.groups()
        num = {k: int(v, 0) for k, v in re.findall(r"(\w+) (0x[0-9a-f]+|\d+)", rest)}
        if what == "mmio_start_success":
            if shut:
                return "a controller started after a shutdown notification", ""
            kernel = kernel or stopping
            stopped = after = 0
        elif what == "mmio_stopped":
            stopping = True
            # Only a first stop starts the count: after an end was announced, or a stop, a command stays counted.
            if stopped == 0 and shut == 0:
                after = 0
            stopped += 1
        elif what == "mmio_shutdown_set":
            if shut == 0:
                after = 0
            shut += 1
        elif not stopping:
            fw_commands += what == "io_cmd"
            fw_writes += what == "write"
            if what == "write" and what_for(num["lba"], num["nlb"]) is None:
                return "a write before the kernel, sectors %d-%d" % (num["lba"], num["lba"] + num["nlb"] - 1), ""
        elif what == "admin_cmd":
            # Delete / create queues, Get Log Page, Identify, Set / Get Features, Asynchronous Event.
            if num["opc"] not in (0, 1, 2, 4, 5, 6, 9, 10, 12):
                return "admin command %#x" % num["opc"], ""
            after += 1
        elif what == "io_cmd":
            after += 1
            op, ns = num["opc"], num["nsid"]
            if op not in (0, 1, 2):
                return "I/O command %#x" % op, ""
            if ns not in ids or (op != 2 and ns != ids[0]):
                return "command %#x to namespace %d" % (op, ns), ""
            flushes, writes, reads = flushes + (op == 0), writes + (op == 1), reads + (op == 2)
            flushed = op == 0 or flushed and op == 2
        elif what == "write":
            seen += 1
            lo, hi = num["lba"], num["lba"] + num["nlb"]
            if num["nsid"] != ids[0] or not any(PARTS[p][0] <= lo and hi <= sum(PARTS[p]) for p in allowed):
                return "a write to namespace %d, sectors %d-%d, not in %s" % (num["nsid"], lo, hi - 1, where), ""
    firmware = "before the kernel: %d commands, %d writes" % (fw_commands, fw_writes)
    if where == "firmware":
        if stopping:
            return "the kernel started", ""
        return (None, firmware) if fw_commands else ("nothing in the trace", "")
    # A start that ends on the way: how far it came does not matter, only that nothing was written.
    if where == "any":
        if writes:
            return "%d write commands" % writes, ""
        return None, "%d reads, %d writes, %d flushes; %s" % (reads, writes, flushes, firmware)
    if not kernel:
        return "no start of the kernel in the trace (%s)" % firmware, ""
    if seen != writes:
        return "%d write commands, %d of them described" % (writes, seen), ""
    if reads == 0:
        return "the kernel read nothing", ""
    if end == "stopped" and (stopped == 0 or after):
        return "the controller was stopped %d times, then %d commands" % (stopped, after), ""
    rule, _, count = end.partition("=")
    if rule in ("shutdown", "unflushed"):
        if shut != int(count) or after:
            return "%d shutdown notifications, %d commands after the first" % (shut, after), ""
        if rule == "shutdown" and not flushed:
            return "no flush between the last write and the shutdown notification", ""
    elif shut:
        return "%d shutdown notifications nobody asked for" % shut, ""
    return None, "%d reads, %d writes, %d flushes; %s" % (reads, writes, flushes, firmware)


def trace_test():
    """The judge itself: made-up traces, (what, lines, where, end, a piece of the problem or None)."""
    boot, system = PARTS["boot"][0], PARTS["system"][0]
    io = lambda op, ns=1: ["pci_nvme_io_cmd cid 5 nsid 0x%x sqid 1 opc 0x%x opname 'x'" % (ns, op)]
    write = lambda lba, n=8, ns=1: io(1, ns) + ["pci_nvme_write cid 5 opname 'x' nsid %d nlb %d count %d lba %d" % (ns, n, n * 512, lba)]
    up, down, told = ["pci_nvme_mmio_start_success x"], ["pci_nvme_mmio_stopped x"], ["pci_nvme_mmio_shutdown_set x"]
    admin = lambda op: ["pci_nvme_admin_cmd cid 5 sqid 0 opc 0x%x opname 'x'" % op]
    firmware, kernel = up + io(2), down + up + io(2)
    full = PARTS["system"][0] + PARTS["system"][1]
    cases = [
        ("a clean start", firmware + kernel + write(system) + io(0), "both", "", None),
        ("a firmware's repair of the GPT", up + io(2) + write(1) + kernel, "none", "", None),
        ("a selector's mark", up + io(2) + write(boot + 64) + kernel, "none", "", None),
        ("a write into another partition before the kernel", up + io(2) + write(PARTS["linux"][0]) + kernel, "both", "", "a write before the kernel"),
        ("a write into DeSo system before the kernel", up + io(2) + write(system) + kernel, "both", "", "a write before the kernel"),
        ("an end in order", firmware + kernel + write(boot) + io(0) + io(2) + told, "both", "shutdown=1", None),
        ("two disks told", firmware + kernel + write(boot) + io(0) + told + told, "both", "shutdown=2", None),
        ("a disk given up", firmware + kernel + write(boot) + down, "both", "stopped", None),
        ("no start of the kernel at all", firmware, "firmware", "", None),
        ("a write, but no start of the kernel", firmware + write(5), "both", "", "no start of the kernel"),
        ("a controller stopped, never started", firmware + down + io(2), "both", "", "no start of the kernel"),
        ("an empty trace", [], "both", "", "no start of the kernel"),
        ("a kernel where none may start", firmware + kernel, "firmware", "", "the kernel started"),
        ("a write where none may be", firmware + kernel + write(boot), "none", "", "a write to"),
        ("a write to the other partition", firmware + kernel + write(system), "boot", "", "a write to"),
        ("a write across a partition's end", firmware + kernel + write(full - 4), "both", "", "a write to"),
        ("a write to the other namespace", firmware + kernel + write(boot, ns=7), "both", "", "to namespace 7"),
        ("a write between the kernel's stop and start", firmware + down + write(5) + up + io(2), "both", "", "a write to"),
        ("a write command without its sectors", firmware + kernel + io(1), "both", "", "of them described"),
        ("TRIM", firmware + kernel + io(9), "both", "", "I/O command 0x9"),
        ("Format", firmware + kernel + admin(0x80), "both", "", "admin command 0x80"),
        ("a command after a stop", firmware + kernel + down + io(2), "both", "stopped", "then 1 commands"),
        ("no stop", firmware + kernel, "both", "stopped", "stopped 0 times"),
        ("nobody told", firmware + kernel + io(0), "both", "shutdown=1", "0 shutdown notifications"),
        ("one of two told", firmware + kernel + io(0) + told, "both", "shutdown=2", "1 shutdown notifications"),
        ("a flush between two notifications", firmware + kernel + told + io(0) + told, "both", "shutdown=2", "1 commands after the first"),
        ("a write between two notifications", firmware + kernel + io(0) + told + write(boot) + told, "both", "shutdown=2", "1 commands after the first"),
        ("a flush before the last write only", firmware + kernel + io(0) + write(boot) + told, "both", "shutdown=1", "no flush between"),
        ("a flush after the end, then a stop", firmware + kernel + told + io(0) + down, "both", "shutdown=1", "1 commands after the first"),
        ("a flush between two notifications, then a stop", firmware + kernel + told + io(0) + told + down, "both", "shutdown=2", "1 commands after the first"),
        ("a read between two stops", firmware + kernel + down + io(2) + down, "both", "stopped", "then 1 commands"),
        ("an end in order, then a stop", firmware + kernel + io(0) + told + down, "both", "shutdown=1", None),
        ("a start after the end", firmware + kernel + io(0) + told + up, "both", "shutdown=1", "started after a shutdown"),
        ("a start that ended before the disk", firmware, "any", "", None),
        ("a start that ended on the way", firmware + kernel, "any", "", None),
        ("a write in a start that ended on the way", firmware + kernel + write(boot), "any", "", "a write to"),
        ("a shutdown nobody asked for", firmware + kernel + told, "both", "", "nobody asked for"),
    ]
    for what, lines, where, end, want in cases:
        got, _ = trace(lines, "1,7", where, end)
        if (got is None) != (want is None) or want and want not in got:
            return "%s: %s, not %s" % (what, got or "accepted", want or "accepted")
    bad = sum(c[4] is not None for c in cases)
    print("%d made-up bad traces refused, %d good ones accepted" % (bad, len(cases) - bad))


def main():
    a = sys.argv[1:]
    if len(a) >= 2 and a[0] == "make":
        make(a[1], a[2:])
    elif len(a) == 3 and a[0] == "table":
        t = mkusb.open_image(a[1], 0, False)
        write_table(t, [a[2]])
        t.flush()
    elif len(a) == 2 and a[0] == "others":
        print(others(a[1]))
    elif len(a) == 3 and a[0] == "part" and a[2] in ("boot", "system"):
        print(part(a[1], a[2]))
    elif len(a) == 2 and a[0] == "stick":
        print(stick(a[1]))
    elif len(a) == 2 and a[0] == "nosystem":
        nosystem(a[1])
    elif len(a) in (4, 5) and a[0] == "trace":
        with open(a[1], errors="replace") as log:
            bad, text = trace(log, a[2], a[3], a[4] if len(a) == 5 else "")
        print(bad or text)
        sys.exit(1 if bad else 0)
    elif a == ["trace-test"]:
        sys.exit(trace_test())
    elif len(a) >= 3 and a[0] == "harm":
        harm(a[1], a[2:])
    elif len(a) == 4 and a[0] == "version":
        open(a[2], "wb").write(reversion(open(a[1], "rb").read(), a[3]))
    elif len(a) == 2 and a[0] == "sector" and a[1] in ("gpt", "boot", "system"):
        print(sector(a[1]))
    else:
        sys.exit("usage: installdisk.py make IMG [WHAT...] | table IMG WHAT | others IMG | sector gpt|boot|system | part IMG boot|system | harm IMG WHAT... | stick IMG | nosystem IMG | trace LOG NSIDS WHERE [END] | trace-test | version EFI OUT x.y.z")


if __name__ == "__main__":
    main()
