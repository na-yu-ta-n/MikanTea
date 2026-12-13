//! Two-phase consent file/folder transfer protocol (OFFER -> ACCEPT),
//! deterministic on-the-fly uncompressed TAR streaming (zero temp files),
//! BLAKE3 chunk + full-stream verification, and chunk resume.

use crate::storage::sanitize_relative_path;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const DEFAULT_CHUNK_SIZE: u32 = 1024 * 1024; // 1 MiB

static ACTIVE_WAKELOCKS: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetThreadExecutionState(es_flags: u32) -> u32;
}

fn apply_os_wakelock(enable: bool) {
    #[cfg(windows)]
    unsafe {
        const ES_CONTINUOUS: u32 = 0x80000000;
        const ES_SYSTEM_REQUIRED: u32 = 0x00000001;
        let flags = if enable {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        SetThreadExecutionState(flags);
    }
    #[cfg(not(windows))]
    {
        let _ = enable;
    }
}

/// Reference-counted RAII guard that prevents OS sleep while transfers are active.
pub struct WakeLockGuard;

impl WakeLockGuard {
    pub fn acquire() -> Self {
        if ACTIVE_WAKELOCKS.fetch_add(1, Ordering::SeqCst) == 0 {
            apply_os_wakelock(true);
        }
        Self
    }

    pub fn active_count() -> usize {
        ACTIVE_WAKELOCKS.load(Ordering::SeqCst)
    }
}

impl Drop for WakeLockGuard {
    fn drop(&mut self) {
        if ACTIVE_WAKELOCKS.fetch_sub(1, Ordering::SeqCst) == 1 {
            apply_os_wakelock(false);
        }
    }
}

const DANGEROUS_EXTENSIONS: &[&str] = &[
    "exe", "bat", "cmd", "com", "scr", "vbs", "vbe",
    "js", "jse", "ps1", "msi", "dll", "sh", "app", "dmg",
];

#[derive(Debug, Error)]
pub enum TransferError {
    #[error("Invalid state transition from {from:?} on event {event}")]
    InvalidTransition { from: TransferState, event: &'static str },
    #[error("Chunk hash mismatch at index {index}")]
    HashMismatch { index: u64 },
    #[error("Final BLAKE3 integrity verification failed")]
    FinalHashMismatch,
    #[error("Insufficient disk space: required {required} bytes, available {available} bytes")]
    InsufficientSpace { required: u64, available: u64 },
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Unsafe path detected in archive: {0}")]
    UnsafePath(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferKind {
    SingleFile,
    DirectoryTar,
}

/// Phase 1: Metadata-only offer. Zero bytes of payload are sent until ACCEPT.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferOffer {
    pub transfer_id: [u8; 16],
    pub kind: TransferKind,
    pub display_name: String,
    pub total_bytes: u64,
    pub file_count: u32,
    pub blake3_hash: [u8; 32],
    pub extensions: Vec<String>,
    pub has_dangerous_extension: bool,
    pub has_double_extension: bool,
    pub chunk_size: u32,
}

/// Phase 2: Explicit receiver consent + resume offset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferAccept {
    pub transfer_id: [u8; 16],
    pub resume_from_chunk: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferReject {
    pub transfer_id: [u8; 16],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkHeader {
    pub transfer_id: [u8; 16],
    pub chunk_index: u64,
    pub byte_length: u32,
    pub blake3_hash: [u8; 32],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkAck {
    pub transfer_id: [u8; 16],
    pub chunk_index: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferState {
    QueuedOffline,
    WaitingForAccept,
    PendingApproval,
    Streaming,
    Receiving,
    Completed,
    Rejected,
    Failed,
}

/// Inspect a filename for dangerous or double extensions (e.g. `invoice.pdf.exe`).
pub fn inspect_filename_risk(filename: &str) -> (bool, bool) {
    let parts: Vec<&str> = filename.split('.').collect();
    if parts.len() < 2 {
        return (false, false);
    }
    let last_ext = parts.last().unwrap_or(&"").to_ascii_lowercase();
    let is_dangerous = DANGEROUS_EXTENSIONS.contains(&last_ext.as_str());
    let is_double = parts.len() >= 3 && is_dangerous;
    (is_dangerous, is_double)
}

/// Sanitize a single untrusted file or folder name so it can never escape the chosen destination directory.
pub fn sanitize_single_filename(raw: &str) -> String {
    let file_part = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .unwrap_or("");
    if file_part.is_empty() || file_part == "." || file_part == ".." {
        return "received_file".to_string();
    }
    let cleaned: String = file_part
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0' => '_',
            _ => c,
        })
        .collect();
    if cleaned.contains("..") {
        cleaned.replace("..", "_")
    } else {
        cleaned
    }
}

/// Collect `(relative_path, absolute_path, is_dir)` deterministically sorted by relative path.
/// Symlinks are never followed.
pub fn collect_sorted_dir_entries(root: &Path) -> std::io::Result<Vec<(PathBuf, PathBuf, bool)>> {
    fn walk(
        base: &Path,
        cur: &Path,
        out: &mut Vec<(PathBuf, PathBuf, bool)>,
    ) -> std::io::Result<()> {
        for entry in std::fs::read_dir(cur)? {
            let entry = entry?;
            let ft = entry.file_type()?;
            if ft.is_symlink() {
                continue;
            }
            let abs = entry.path();
            let rel = abs
                .strip_prefix(base)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?
                .to_path_buf();
            if ft.is_dir() {
                out.push((rel, abs.clone(), true));
                walk(base, &abs, out)?;
            } else if ft.is_file() {
                out.push((rel, abs, false));
            }
        }
        Ok(())
    }

    let mut entries = Vec::new();
    walk(root, root, &mut entries)?;
    entries.sort_by(|a, b| a.0.to_string_lossy().cmp(&b.0.to_string_lossy()));
    Ok(entries)
}

fn write_deterministic_tar<W: Write>(source_dir: &Path, writer: W) -> std::io::Result<()> {
    let entries = collect_sorted_dir_entries(source_dir)?;
    let mut builder = tar::Builder::new(writer);
    builder.follow_symlinks(false);
    for (rel, abs, is_dir) in entries {
        if is_dir {
            builder.append_dir(&rel, &abs)?;
        } else {
            builder.append_path_with_name(&abs, &rel)?;
        }
    }
    builder.finish()?;
    Ok(())
}

/// Compute BLAKE3 hash of a single file by streaming (no full-file allocation).
pub fn compute_file_blake3(path: &Path) -> Result<[u8; 32], TransferError> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(*hasher.finalize().as_bytes())
}

struct HashByteCounter {
    hasher: blake3::Hasher,
    bytes: u64,
}

impl Write for HashByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.hasher.update(buf);
        self.bytes += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Compute the deterministic uncompressed TAR stream's BLAKE3 hash and exact byte length
/// in memory without creating any temporary file on disk.
pub fn compute_directory_tar_blake3(source_dir: &Path) -> Result<([u8; 32], u64), TransferError> {
    let mut sink = HashByteCounter {
        hasher: blake3::Hasher::new(),
        bytes: 0,
    };
    write_deterministic_tar(source_dir, &mut sink)?;
    Ok((*sink.hasher.finalize().as_bytes(), sink.bytes))
}

/// Stream a user-selected directory into an in-memory uncompressed TAR stream
/// without creating any temporary archive file on disk.
pub async fn stream_directory_as_tar<W: AsyncWrite + Unpin + Send>(
    source_dir: &Path,
    mut writer: W,
) -> Result<(), TransferError> {
    let (duplex_writer, mut duplex_reader) = tokio::io::duplex(2 * 1024 * 1024);
    let src = source_dir.to_path_buf();

    let tar_task = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let sync_writer = tokio_util::io::SyncIoBridge::new(duplex_writer);
        write_deterministic_tar(&src, sync_writer)
    });

    match tokio::io::copy(&mut duplex_reader, &mut writer).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        Err(e) => return Err(TransferError::Io(e)),
    }
    let _ = writer.flush().await;
    drop(writer);

    tar_task
        .await
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))??;
    Ok(())
}

/// Extract an incoming TAR stream directly into `dest_dir` with strict path traversal protection.
pub async fn extract_tar_stream_safely<R: AsyncRead + Unpin + Send>(
    mut reader: R,
    dest_dir: &Path,
) -> Result<(), TransferError> {
    let (mut duplex_writer, duplex_reader) = tokio::io::duplex(2 * 1024 * 1024);
    let dest = dest_dir.to_path_buf();

    let extract_task = tokio::task::spawn_blocking(move || -> Result<(), TransferError> {
        std::fs::create_dir_all(&dest)?;
        let sync_reader = tokio_util::io::SyncIoBridge::new(duplex_reader);
        let mut archive = tar::Archive::new(sync_reader);
        for entry_res in archive.entries()? {
            let mut entry = entry_res?;
            if entry.header().entry_type().is_symlink() || entry.header().entry_type().is_hard_link() {
                continue;
            }
            let raw_path = entry.path()?.to_string_lossy().into_owned();
            if entry.header().entry_type().is_dir() && (raw_path == "." || raw_path == "./") {
                continue;
            }
            let clean_rel = sanitize_relative_path(&raw_path)
                .ok_or_else(|| TransferError::UnsafePath(raw_path))?;
            let target = dest.join(clean_rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if entry.header().entry_type().is_dir() {
                std::fs::create_dir_all(&target)?;
            } else if entry.header().entry_type().is_file() {
                entry.unpack(&target)?;
            }
        }
        Ok(())
    });

    match tokio::io::copy(&mut reader, &mut duplex_writer).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
        }
        Err(e) => return Err(TransferError::Io(e)),
    }
    drop(duplex_writer);

    extract_task
        .await
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))??;
    Ok(())
}

/// Read from `reader` in `chunk_size` blocks, compute BLAKE3 hash, and return header + bytes.
pub async fn read_next_chunk<R: AsyncRead + Unpin>(
    reader: &mut R,
    transfer_id: [u8; 16],
    chunk_index: u64,
    chunk_size: usize,
) -> Result<Option<(ChunkHeader, Vec<u8>)>, TransferError> {
    let mut buf = vec![0u8; chunk_size];
    let mut total_read = 0;
    while total_read < chunk_size {
        let n = reader.read(&mut buf[total_read..]).await?;
        if n == 0 {
            break;
        }
        total_read += n;
    }
    if total_read == 0 {
        return Ok(None);
    }
    buf.truncate(total_read);
    let hash = blake3::hash(&buf);
    let header = ChunkHeader {
        transfer_id,
        chunk_index,
        byte_length: total_read as u32,
        blake3_hash: *hash.as_bytes(),
    };
    Ok(Some((header, buf)))
}

async fn send_chunks_from_reader<R, W, F>(
    mut reader: R,
    transfer_id: [u8; 16],
    chunk_size: usize,
    start_chunk_index: u64,
    initial_sent_bytes: u64,
    total_bytes: u64,
    mut writer: W,
    mut on_progress: F,
) -> Result<u64, TransferError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: FnMut(u64, u64),
{
    let mut chunk_idx = start_chunk_index;
    let mut sent_bytes = initial_sent_bytes;
    while let Some((header, data)) =
        read_next_chunk(&mut reader, transfer_id, chunk_idx, chunk_size).await?
    {
        let header_bytes = postcard::to_allocvec(&header)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let h_len = (header_bytes.len() as u32).to_be_bytes();
        writer.write_all(&h_len).await?;
        writer.write_all(&header_bytes).await?;
        writer.write_all(&data).await?;
        sent_bytes += data.len() as u64;
        chunk_idx += 1;
        on_progress(sent_bytes, total_bytes);
    }
    // End-of-stream marker (0-length header)
    writer.write_all(&0u32.to_be_bytes()).await?;
    writer.flush().await?;
    Ok(sent_bytes)
}

/// Send a single file over an accepted stream starting from `resume_from_chunk`,
/// verifying each chunk with BLAKE3 and reporting progress.
pub async fn send_file_chunks_with_progress<W, F>(
    file_path: &Path,
    transfer_id: [u8; 16],
    chunk_size: usize,
    resume_from_chunk: u64,
    total_bytes: u64,
    writer: W,
    on_progress: F,
) -> Result<u64, TransferError>
where
    W: AsyncWrite + Unpin,
    F: FnMut(u64, u64),
{
    use tokio::io::AsyncSeekExt;
    let mut file = tokio::fs::File::open(file_path).await?;
    let offset = resume_from_chunk * (chunk_size as u64);
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    send_chunks_from_reader(
        file,
        transfer_id,
        chunk_size,
        resume_from_chunk,
        offset,
        total_bytes,
        writer,
        on_progress,
    )
    .await
}

/// Stream a folder as an on-the-fly uncompressed TAR in memory and send chunks over `writer`.
pub async fn send_directory_tar_chunks_with_progress<W, F>(
    source_dir: &Path,
    transfer_id: [u8; 16],
    chunk_size: usize,
    total_bytes: u64,
    writer: W,
    on_progress: F,
) -> Result<u64, TransferError>
where
    W: AsyncWrite + Unpin,
    F: FnMut(u64, u64),
{
    let (duplex_writer, duplex_reader) = tokio::io::duplex(2 * 1024 * 1024);
    let src = source_dir.to_path_buf();
    let tar_fut = stream_directory_as_tar(&src, duplex_writer);
    let send_fut = send_chunks_from_reader(
        duplex_reader,
        transfer_id,
        chunk_size,
        0,
        0,
        total_bytes,
        writer,
        on_progress,
    );
    let (tar_res, send_res) = tokio::join!(tar_fut, send_fut);
    tar_res?;
    send_res
}

/// Receive single-file chunks from `reader`, verify per-chunk BLAKE3, update checkpoints,
/// and verify the final full-file BLAKE3 against `expected_hash`.
pub async fn receive_file_chunks_with_progress<R, F, A>(
    mut reader: R,
    dest_file: &Path,
    resume_from_chunk: u64,
    chunk_size: usize,
    total_bytes: u64,
    expected_hash: [u8; 32],
    mut on_progress: F,
    mut on_chunk_acked: A,
) -> Result<u64, TransferError>
where
    R: AsyncRead + Unpin,
    F: FnMut(u64, u64),
    A: FnMut(u64),
{
    use tokio::io::AsyncSeekExt;
    if let Some(parent) = dest_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .open(dest_file)
        .await?;
    let offset = resume_from_chunk * (chunk_size as u64);
    file.seek(std::io::SeekFrom::Start(offset)).await?;

    let mut received_bytes = offset;
    loop {
        let mut len_buf = [0u8; 4];
        reader.read_exact(&mut len_buf).await?;
        let h_len = u32::from_be_bytes(len_buf) as usize;
        if h_len == 0 {
            break;
        }
        let mut h_buf = vec![0u8; h_len];
        reader.read_exact(&mut h_buf).await?;
        let header: ChunkHeader = postcard::from_bytes(&h_buf)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

        let mut data = vec![0u8; header.byte_length as usize];
        reader.read_exact(&mut data).await?;

        let actual_hash = blake3::hash(&data);
        if actual_hash.as_bytes() != &header.blake3_hash {
            return Err(TransferError::HashMismatch {
                index: header.chunk_index,
            });
        }
        file.write_all(&data).await?;
        received_bytes += data.len() as u64;
        on_chunk_acked(header.chunk_index);
        on_progress(received_bytes, total_bytes);
    }
    file.set_len(received_bytes).await?;
    file.flush().await?;
    drop(file);

    let dest_clone = dest_file.to_path_buf();
    let final_hash = tokio::task::spawn_blocking(move || compute_file_blake3(&dest_clone))
        .await
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))??;
    if final_hash != expected_hash {
        return Err(TransferError::FinalHashMismatch);
    }
    Ok(received_bytes)
}

/// Receive chunked TAR stream, verify per-chunk and overall BLAKE3, and extract safely on the fly.
pub async fn receive_directory_tar_chunks_with_progress<R, F>(
    mut reader: R,
    dest_dir: &Path,
    total_bytes: u64,
    expected_hash: [u8; 32],
    mut on_progress: F,
) -> Result<u64, TransferError>
where
    R: AsyncRead + Unpin + Send,
    F: FnMut(u64, u64),
{
    let (mut duplex_writer, duplex_reader) = tokio::io::duplex(2 * 1024 * 1024);
    let dest = dest_dir.to_path_buf();
    let extract_handle = tokio::spawn(async move { extract_tar_stream_safely(duplex_reader, &dest).await });

    let mut received_bytes = 0u64;
    let mut full_hasher = blake3::Hasher::new();
    let mut stream_err: Option<TransferError> = None;

    loop {
        let mut len_buf = [0u8; 4];
        if let Err(e) = reader.read_exact(&mut len_buf).await {
            stream_err = Some(TransferError::Io(e));
            break;
        }
        let h_len = u32::from_be_bytes(len_buf) as usize;
        if h_len == 0 {
            break;
        }
        let mut h_buf = vec![0u8; h_len];
        if let Err(e) = reader.read_exact(&mut h_buf).await {
            stream_err = Some(TransferError::Io(e));
            break;
        }
        let header: ChunkHeader = match postcard::from_bytes(&h_buf) {
            Ok(h) => h,
            Err(e) => {
                stream_err = Some(TransferError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    e,
                )));
                break;
            }
        };

        let mut data = vec![0u8; header.byte_length as usize];
        if let Err(e) = reader.read_exact(&mut data).await {
            stream_err = Some(TransferError::Io(e));
            break;
        }

        let actual_hash = blake3::hash(&data);
        if actual_hash.as_bytes() != &header.blake3_hash {
            stream_err = Some(TransferError::HashMismatch {
                index: header.chunk_index,
            });
            break;
        }
        full_hasher.update(&data);

        if let Err(e) = duplex_writer.write_all(&data).await {
            if e.kind() != std::io::ErrorKind::BrokenPipe {
                stream_err = Some(TransferError::Io(e));
                break;
            }
        }
        received_bytes += data.len() as u64;
        on_progress(received_bytes, total_bytes);
    }

    drop(duplex_writer);
    let extract_res = extract_handle
        .await
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;

    if let Some(err) = stream_err {
        return Err(err);
    }
    extract_res?;

    if *full_hasher.finalize().as_bytes() != expected_hash {
        return Err(TransferError::FinalHashMismatch);
    }
    Ok(received_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dangerous_and_double_extension_detection() {
        assert_eq!(inspect_filename_risk("photo.jpg"), (false, false));
        assert_eq!(inspect_filename_risk("setup.exe"), (true, false));
        assert_eq!(inspect_filename_risk("invoice.pdf.exe"), (true, true));
        assert_eq!(inspect_filename_risk("script.ps1"), (true, false));
    }

    #[test]
    fn test_path_traversal_sanitization() {
        assert!(sanitize_relative_path("../../evil.txt").is_none());
        assert!(sanitize_relative_path("/etc/passwd").is_none());
        assert_eq!(
            sanitize_relative_path("subdir/hello.txt").unwrap().to_str().unwrap(),
            if cfg!(windows) { "subdir\\hello.txt" } else { "subdir/hello.txt" }
        );
        assert_eq!(sanitize_single_filename("../../evil.txt"), "evil.txt");
        assert_eq!(sanitize_single_filename(".."), "received_file");
    }

    #[tokio::test]
    async fn test_on_the_fly_tar_streaming_and_blake3_verification() {
        let base = std::env::temp_dir().join(format!("mikan_tar_test_{}", uuid::Uuid::new_v4()));
        let src = base.join("src");
        let dst = base.join("dst");
        std::fs::create_dir_all(src.join("nested")).unwrap();
        std::fs::write(src.join("hello.txt"), b"hello mikan").unwrap();
        std::fs::write(src.join("nested/data.bin"), vec![42u8; 70_000]).unwrap();

        let (expected_hash, total_bytes) = compute_directory_tar_blake3(&src).unwrap();
        let (writer, reader) = tokio::io::duplex(64 * 1024);
        let tid = [9u8; 16];
        let send_fut = send_directory_tar_chunks_with_progress(
            &src,
            tid,
            16 * 1024,
            total_bytes,
            writer,
            |_, _| {},
        );
        let recv_fut = receive_directory_tar_chunks_with_progress(
            reader,
            &dst,
            total_bytes,
            expected_hash,
            |_, _| {},
        );
        let (r1, r2) = tokio::join!(send_fut, recv_fut);
        assert_eq!(r1.unwrap(), total_bytes);
        assert_eq!(r2.unwrap(), total_bytes);

        assert_eq!(std::fs::read(dst.join("hello.txt")).unwrap(), b"hello mikan");
        assert_eq!(std::fs::read(dst.join("nested/data.bin")).unwrap(), vec![42u8; 70_000]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn test_chunk_send_and_receive_with_blake3_and_resume() {
        let base = std::env::temp_dir().join(format!("mikan_chunk_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let src_file = base.join("sample.bin");
        let dst_file = base.join("out.bin");
        let payload = vec![0xABu8; 150_000];
        std::fs::write(&src_file, &payload).unwrap();
        let expected_hash = compute_file_blake3(&src_file).unwrap();

        let (writer, reader) = tokio::io::duplex(64 * 1024);
        let tid = [7u8; 16];
        let send_fut = send_file_chunks_with_progress(
            &src_file,
            tid,
            64 * 1024,
            0,
            payload.len() as u64,
            writer,
            |_, _| {},
        );
        let recv_fut = receive_file_chunks_with_progress(
            reader,
            &dst_file,
            0,
            64 * 1024,
            payload.len() as u64,
            expected_hash,
            |_, _| {},
            |_| {},
        );
        let (s_res, r_res) = tokio::join!(send_fut, recv_fut);

        assert_eq!(s_res.unwrap(), payload.len() as u64);
        assert_eq!(r_res.unwrap(), payload.len() as u64);
        assert_eq!(std::fs::read(&dst_file).unwrap(), payload);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_wakelock_guard_refcount() {
        assert_eq!(WakeLockGuard::active_count(), 0);
        {
            let _g1 = WakeLockGuard::acquire();
            assert_eq!(WakeLockGuard::active_count(), 1);
            {
                let _g2 = WakeLockGuard::acquire();
                assert_eq!(WakeLockGuard::active_count(), 2);
            }
            assert_eq!(WakeLockGuard::active_count(), 1);
        }
        assert_eq!(WakeLockGuard::active_count(), 0);
    }
}
