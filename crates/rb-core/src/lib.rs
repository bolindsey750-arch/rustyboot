//! rustyboot engine: drives, disk images, filesystems and the ISO catalog.

pub mod catalog;
pub mod checksum;
pub mod disk;
pub mod download;
pub mod fat32;
pub mod image;
pub mod iso;
pub mod job;
pub mod settings;
pub mod unattend;
pub mod usb;
pub mod util;
pub mod wim;
pub mod write;

#[cfg(test)]
mod tests;
