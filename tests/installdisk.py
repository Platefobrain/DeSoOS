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
import hashlib
import os
import struct
import sys
import time
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tools"))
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
    elif len(a) == 2 and a[0] == "sector" and a[1] in ("gpt", "boot", "system"):
        print(sector(a[1]))
    else:
        sys.exit("usage: installdisk.py make IMG [WHAT...] | table IMG WHAT | others IMG | sector gpt|boot|system")


if __name__ == "__main__":
    main()
