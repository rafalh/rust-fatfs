//! Corrupted volumes must be reported as errors, without panicking.

use std::io::Cursor;

use fatfs::{FileSystem, FsOptions};

const FAT32_IMG: &str = "resources/fat32.img";

const BPB_FATS: usize = 0x10;
const BPB_TOTAL_SECTORS_32: usize = 0x20;
const BPB_SECTORS_PER_FAT_32: usize = 0x24;
const BPB_EXTENDED_FLAGS: usize = 0x28;

fn patch_u32(img: &mut [u8], pos: usize, value: u32) {
    img[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
}

fn mounts(img: Vec<u8>) -> bool {
    FileSystem::new(Cursor::new(img), FsOptions::new()).is_ok()
}

#[test]
fn test_fats_size_overflow() {
    let mut img = std::fs::read(FAT32_IMG).unwrap();
    assert!(mounts(img.clone()));
    img[BPB_FATS] = 2;
    patch_u32(&mut img, BPB_SECTORS_PER_FAT_32, 0x8000_0000);
    assert!(!mounts(img));
}

#[test]
fn test_fat_entries_overflow() {
    // A valid but huge FAT: its size in bits doesn't fit in 32 bits
    let mut img = std::fs::read(FAT32_IMG).unwrap();
    img[BPB_FATS] = 1;
    patch_u32(&mut img, BPB_SECTORS_PER_FAT_32, 0x0100_0000);
    patch_u32(&mut img, BPB_TOTAL_SECTORS_32, 0x0200_0000);
    assert!(mounts(img));
}

#[test]
fn test_invalid_active_fat() {
    let mut img = std::fs::read(FAT32_IMG).unwrap();
    img[BPB_EXTENDED_FLAGS] = 0x8F;
    assert!(!mounts(img));
}
