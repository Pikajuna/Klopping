//! Disk-backed storage for replay-buffer video payloads.
//!
//! Long replay buffers (10–30 minutes at high bitrates) can hold several gigabytes of encoded
//! video. Instead of keeping that on the heap, each packet's payload is copied into a
//! memory-mapped temporary file and the packet keeps a [`Bytes`] view into the mapping.
//! The mapped pages are file-backed, so Windows can write them out and drop them from RAM
//! under memory pressure instead of growing the process commit charge, and the muxers read
//! them exactly like heap packets.
//!
//! Segment files are opened with `FILE_FLAG_DELETE_ON_CLOSE`: a segment disappears from disk
//! as soon as the last packet that points into it is evicted, and Windows removes it even if
//! Klopping crashes.

use bytes::Bytes;
use klopping_core::{KloppingError, Result};
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};

/// Size of one segment file. Each holds several seconds of video at typical bitrates.
const SEGMENT_BYTES: usize = 64 * 1024 * 1024;
/// Payload offsets are aligned so packets never share a cache line across writer/readers.
const ALIGN: usize = 64;

const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x0000_0100;

static SEGMENT_SEQ: AtomicU64 = AtomicU64::new(0);

struct Segment {
    base: *mut u8,
    capacity: usize,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    mapping: HANDLE,
    // Dropped last: closing the file handle deletes the file.
    _file: File,
}

// The mapping is only written by the single `SpillWriter` that owns the segment, into byte
// ranges no reader has seen yet; every published range is immutable afterwards.
unsafe impl Send for Segment {}
unsafe impl Sync for Segment {}

impl Segment {
    fn create(dir: &Path, capacity: usize) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let seq = SEGMENT_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("replay-{}-{seq}.bin", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .attributes(FILE_ATTRIBUTE_TEMPORARY)
            .open(&path)?;

        let size = capacity as u64;
        unsafe {
            let mapping = CreateFileMappingW(
                HANDLE(file.as_raw_handle()),
                None,
                PAGE_READWRITE,
                (size >> 32) as u32,
                size as u32,
                PCWSTR::null(),
            )
            .map_err(|e| KloppingError::Encoder(format!("Replay buffer file mapping failed: {e}")))?;
            let view = MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, capacity);
            if view.Value.is_null() {
                let err = windows::core::Error::from_win32();
                let _ = CloseHandle(mapping);
                return Err(KloppingError::Encoder(format!(
                    "Replay buffer file view failed: {err}"
                )));
            }
            Ok(Self {
                base: view.Value as *mut u8,
                capacity,
                view,
                mapping,
                _file: file,
            })
        }
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.mapping);
        }
    }
}

/// A packet payload living inside a mapped segment.
struct SpilledSlice {
    segment: Arc<Segment>,
    offset: usize,
    len: usize,
}

impl AsRef<[u8]> for SpilledSlice {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `offset..offset + len` was fully written before this slice was created and
        // is never written again; the segment (and its mapping) outlives this slice.
        unsafe { std::slice::from_raw_parts(self.segment.base.add(self.offset), self.len) }
    }
}

/// Appends payloads to rolling segment files. Owned by the replay buffer's video state.
pub struct SpillWriter {
    dir: PathBuf,
    current: Option<Arc<Segment>>,
    used: usize,
}

impl SpillWriter {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            current: None,
            used: 0,
        }
    }

    /// Copy `data` into the current segment and return a view of the stored copy.
    pub fn store(&mut self, data: &[u8]) -> Result<Bytes> {
        if data.is_empty() {
            return Ok(Bytes::new());
        }
        let fits = self
            .current
            .as_ref()
            .is_some_and(|seg| self.used + data.len() <= seg.capacity);
        if !fits {
            let capacity = SEGMENT_BYTES.max(data.len().next_multiple_of(ALIGN));
            self.current = Some(Arc::new(Segment::create(&self.dir, capacity)?));
            self.used = 0;
        }
        let segment = self.current.as_ref().expect("segment was just ensured").clone();
        let offset = self.used;
        // SAFETY: the range is inside the mapping and has not been handed out yet.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), segment.base.add(offset), data.len());
        }
        self.used = (offset + data.len()).next_multiple_of(ALIGN);
        Ok(Bytes::from_owner(SpilledSlice {
            segment,
            offset,
            len: data.len(),
        }))
    }
}

/// Remove segment files left behind by a previous run. Files still open in another
/// process cannot be deleted and are skipped.
pub fn clean_stale_segments(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_segment = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("replay-") && n.ends_with(".bin"));
        if is_segment {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spilled_payloads_read_back_and_files_are_deleted_when_dropped() {
        let dir = std::env::temp_dir().join(format!("klopping-spill-test-{}", std::process::id()));
        let mut writer = SpillWriter::new(dir.clone());
        let a = writer.store(&[1, 2, 3]).unwrap();
        let big = vec![7u8; SEGMENT_BYTES + 10];
        let b = writer.store(&big).unwrap();
        let c = writer.store(&[9; 100]).unwrap();
        assert_eq!(&a[..], &[1, 2, 3]);
        assert_eq!(b.len(), big.len());
        assert!(b.iter().all(|&x| x == 7));
        assert_eq!(&c[..], &[9; 100][..]);
        assert!(std::fs::read_dir(&dir).unwrap().count() >= 2);

        drop((a, b, c, writer));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "segments must be deleted");
        std::fs::remove_dir_all(dir).ok();
    }
}
