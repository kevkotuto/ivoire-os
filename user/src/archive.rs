//! Bounded ZIP and tar.gz codecs usable inside ivOS applications without allocation.
#[path = "formats/targz.rs"]
pub mod targz;
#[path = "formats/zip.rs"]
pub mod zip;
#[path = "formats/zip_write.rs"]
pub mod zip_write;
