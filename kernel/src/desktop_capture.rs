//! Persist a selected area of a frozen desktop frame under its own new filename.
#[path = "capture_png.rs"]
mod png;

pub(crate) fn save(
    origin_x: usize,
    origin_y: usize,
    width: usize,
    height: usize,
    stride: usize,
    pixels: &[u32],
) -> Result<(), u64> {
    use crate::{
        desktop_files, sysabi,
        tmpfs::{self, FsError, Kind},
        vfs,
    };
    let data = png::encode(origin_x, origin_y, width, height, stride, pixels)?;
    vfs::with_fs(|fs| {
        let home = desktop_files::ensure_home(fs).map_err(vfs::fs_errno)?;
        for index in 1..=tmpfs::MAX_ENTRIES + 1 {
            let name = alloc::format!("Capture-{index:03}.png");
            let node = match fs.create(home, name.as_bytes(), Kind::File) {
                Ok(id) => id,
                Err(FsError::Exists) => continue,
                Err(error) => return Err(vfs::fs_errno(error)),
            };
            let result = fs
                .write(node, 0, &data)
                .map_err(vfs::fs_errno)
                .and_then(|_| vfs::sync_fs(fs, None));
            if result.is_err() {
                fs.unlink(home, name.as_bytes())
                    .expect("new uncommitted capture");
            }
            return result.map(|_| ());
        }
        Err(sysabi::ENOSPC)
    })
}
