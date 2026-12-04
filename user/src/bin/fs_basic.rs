//! The file-system contract. Capabilities: 0 = Console, 1 = Spawner, 2 = the root directory (READ|WRITE|EXEC|DUP).
//! Exit code = number of the first failed check.
#![no_std]
#![no_main]

use libivoire::{
    cap_close, check, fstat, ftruncate, initial_handle, mkdir, open, openat, pread, program, pwrite, readdir, rights, spawn_file,
    unlink, wait, EBADF, EEXIST, EFAULT, EINVAL, ENOENT, ENOTDIR, ENOTEMPTY, EPERM,
};

fn name_of(entry: &[u8; 72], len: i64) -> &[u8] {
    &entry[..len as usize]
}

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let (spawner, root) = (initial_handle(1), initial_handle(2));
    let mut status = 0i64;
    // the initial tree: /bin holds the programs
    let bin = openat(root, b"bin", open::READ | open::DIR);
    check!(1, bin > 0);
    let bin = bin as u64;
    let (mut entry, mut found, mut count) = ([0u8; 72], false, 0u64);
    loop {
        let len = readdir(bin, count, &mut entry);
        if len <= 0 {
            break;
        }
        found |= name_of(&entry, len) == b"hello_exit" && entry[64] == 1;
        count += 1;
    }
    check!(2, found && count >= 10);
    // create, write, read back, stat
    let file = openat(root, b"tmp/note", open::CREATE | open::WRITE | open::READ);
    check!(3, file > 0);
    let file = file as u64;
    check!(4, pwrite(file, b"hello fs", 0) == 8);
    let mut buffer = [0u8; 16];
    check!(5, pread(file, &mut buffer[..2], 6) == 2 && &buffer[..2] == b"fs");
    let mut stat = [0u64; 3];
    check!(6, fstat(file, &mut stat) == 0 && stat == [1, 8, 1]);
    check!(7, pwrite(file, b"!", 12) == 1 && fstat(file, &mut stat) == 0 && stat[1] == 13); // a gap is zero filled
    check!(8, pread(file, &mut buffer, 8) == 5 && buffer[..5] == [0, 0, 0, 0, b'!']);
    check!(9, pread(file, &mut buffer, u64::MAX) == 0); // far past the end
    // names and paths
    check!(10, openat(root, b"tmp/note", open::CREATE | open::EXCL | open::WRITE) == EEXIST);
    check!(11, openat(root, b"tmp/missing", open::READ) == ENOENT);
    check!(12, openat(root, b"tmp/../bin", open::READ | open::DIR) == EINVAL); // `..` never works
    check!(13, openat(root, b"../x", open::READ) == EINVAL);
    check!(14, openat(root, b"/bin/hello_exit", open::READ) > 0); // absolute means relative to the directory capability
    check!(15, openat(root, b"tmp/note", open::READ | open::DIR) == ENOTDIR);
    check!(16, openat(root, b"", open::READ) == EINVAL);
    check!(17, openat(root, b"tmp/note", 0x4000) == EINVAL); // unknown flag
    // rights only shrink: a read-only directory capability cannot give write access
    let readonly_tmp = openat(root, b"tmp", open::READ | open::DIR);
    check!(18, readonly_tmp > 0);
    let readonly_tmp = readonly_tmp as u64;
    check!(19, openat(readonly_tmp, b"x", open::CREATE | open::WRITE) == EPERM);
    check!(20, openat(readonly_tmp, b"note", open::WRITE) == EPERM);
    check!(21, openat(readonly_tmp, b"note", open::READ) > 0);
    check!(22, mkdir(readonly_tmp, b"sub") == EPERM && unlink(readonly_tmp, b"note") == EPERM);
    // directories and unlink semantics
    check!(23, mkdir(root, b"tmp/sub") == 0 && mkdir(root, b"tmp/sub") == EEXIST);
    check!(24, openat(root, b"tmp/sub/inner", open::CREATE | open::WRITE) > 0);
    check!(25, unlink(root, b"tmp/sub") == ENOTEMPTY);
    check!(26, unlink(root, b"tmp/sub/inner") == 0 && unlink(root, b"tmp/sub") == 0 && unlink(root, b"tmp/sub") == ENOENT);
    check!(27, unlink(root, b"tmp/note") == 0);
    check!(28, openat(root, b"tmp/note", open::READ) == ENOENT);
    check!(29, pread(file, &mut buffer[..4], 0) == 4 && &buffer[..4] == b"hell"); // an unlinked file lives while it is open
    check!(30, ftruncate(file, 3) == 0 && fstat(file, &mut stat) == 0 && stat[1] == 3);
    check!(31, cap_close(file) == 0);
    // bad pointers change nothing
    let kernel = 0xffff_ff80_0000_1000u64;
    check!(32, libivoire::syscall4(libivoire::SYS_PREAD, bin, kernel, 8, 0) == EFAULT || libivoire::syscall4(libivoire::SYS_PREAD, bin, kernel, 8, 0) < 0);
    check!(33, libivoire::syscall2(libivoire::SYS_FSTAT, bin, kernel) == EFAULT);
    check!(34, libivoire::syscall3(libivoire::SYS_OPENAT, root, kernel, 3) == EFAULT);
    check!(35, libivoire::syscall3(libivoire::SYS_READDIR, bin, 0, 0) == EFAULT);
    check!(36, pread(0xdead, &mut buffer, 0) == EBADF && pread(libivoire::initial_handle(0), &mut buffer, 0) == EPERM);
    // executing a file: the ELF in /bin, a file without the EXEC right, a file that is not an ELF
    let program_file = openat(root, b"bin/hello_exit", open::READ | open::EXEC);
    check!(37, program_file > 0);
    let child = spawn_file(spawner, program_file as u64, &[]);
    check!(38, child > 0 && wait(child as u64, &mut status) == 0 && status == 42);
    let no_exec = openat(root, b"bin/hello_exit", open::READ);
    check!(39, spawn_file(spawner, no_exec as u64, &[]) == EPERM);
    let junk = openat(root, b"tmp/junk", open::CREATE | open::WRITE | open::READ | open::EXEC);
    check!(40, junk > 0 && pwrite(junk as u64, b"not an ELF at all, just text", 0) == 28);
    check!(41, spawn_file(spawner, junk as u64, &[]) == EINVAL);
    // a file capability can be handed to a child, with fewer rights
    let data = openat(root, b"tmp/data", open::CREATE | open::WRITE | open::READ);
    check!(42, data > 0 && pwrite(data as u64, b"Z", 0) == 1);
    let reader = openat(root, b"bin/file_first_byte", open::READ | open::EXEC);
    let child = spawn_file(spawner, reader as u64, &[(data as u64, rights::READ)]);
    check!(43, child > 0 && wait(child as u64, &mut status) == 0 && status == i64::from(b'Z'));
    let child = spawn_file(spawner, reader as u64, &[(data as u64, rights::WRITE)]); // the child holds a write-only copy
    check!(44, child > 0 && wait(child as u64, &mut status) == 0 && status == 255); // ...and cannot read it
    // a file opened read-only cannot be written; truncating needs the right to write
    let ro = openat(root, b"tmp/data", open::READ);
    check!(45, ro > 0 && pwrite(ro as u64, b"Y", 0) == EPERM && ftruncate(ro as u64, 0) == EPERM);
    check!(46, openat(root, b"tmp/data", open::READ | open::TRUNC) == EINVAL);
    check!(47, pread(ro as u64, &mut buffer[..1], 0) == 1 && buffer[0] == b'Z'); // nothing was changed by the refused calls
    // transmissibility is inherited: nothing opened through a directory capability without DUP can be handed on
    let nodup_root = libivoire::cap_dup(root, rights::READ | rights::WRITE | rights::EXEC);
    check!(48, nodup_root > 0);
    let inherited = openat(nodup_root as u64, b"tmp/data", open::READ);
    check!(49, inherited > 0 && spawn_file(spawner, reader as u64, &[(inherited as u64, rights::READ)]) == EPERM);
    let _ = program::FILE_FIRST_BYTE;
    libivoire::exit(0)
}
