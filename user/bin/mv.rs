// mv <source> <target> – moves a file: one rename on the same file system (DeSoFS: one
// transaction, nothing copied); a copy + delete only where rename is not supported (between / and
// /disk, FAT32, the RAM file system – or a system before ABI 1.2).
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

#[path = "../lib/copy.rs"]
mod copy;

entry!(main);

fn main(args: deso::Args) -> i32 {
    let (Some(src), Some(dst), None) = (args.get(1), args.get(2), args.get(3)) else {
        eprintln!("usage: mv <src> <dst>   (dst may be a directory)");
        return 2;
    };
    match deso::stat(src) {
        Ok(s) if s.is_dir => {
            eprintln!("mv: {}: moving directories is not supported yet", src);
            return 1;
        }
        Err(e) => {
            eprintln!("mv: {}: {}", src, deso::strerror(e));
            return 1;
        }
        _ => {}
    }
    let to = copy::target(src, dst);
    match deso::rename(src, &to) {
        0 => return 0,
        deso::ERROR_NOT_SUPPORTED | deso::ERROR_NOT_IMPLEMENTED => {}
        e => {
            eprintln!("mv: {} -> {}: {}", src, to, deso::strerror(e));
            return 1;
        }
    }
    if let Err(e) = copy::copy_file(src, dst) {
        eprintln!("mv: {}", e);
        return 1;
    }
    let r = deso::unlink(src);
    if r < 0 {
        eprintln!("mv: copied, but cannot remove {}: {}", src, deso::strerror(r));
        return 1;
    }
    0
}
