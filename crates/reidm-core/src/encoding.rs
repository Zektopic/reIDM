//! Files that a server sends packed for the way (`Content-Encoding`), though it wasn't asked to.
//!
//! reIDM asks for a file as it is stored, but some servers send gzip or Brotli all the same, and an
//! installer saved like that doesn't start. The bytes are fetched as they come, ranges and all,
//! and unpacked once they are all here.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

/// How the server says the file is packed, if reIDM knows the way.
pub(crate) fn known(header: &str) -> Option<String> {
    let h = header.trim().to_ascii_lowercase();
    match h.as_str() {
        "gzip" | "x-gzip" => Some("gzip".into()),
        "deflate" | "br" => Some(h),
        _ => None,
    }
}

/// Whether a file of this name is packed by itself: servers often say so in that header, and
/// the file has to stay as it is.
fn packed_by_name(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    ["gz", "tgz", "taz", "z", "svgz", "emz", "wmz", "crate", "br"].contains(&ext.as_str())
}

/// Brotli, up to the end of the file. Nothing in its first bytes says that a file is packed like this, so one
/// that isn't, whatever the header says, is known by an error on the way, or by bytes after the end.
struct Brotli(brotli_decompressor::Decompressor<io::BufReader<File>>);

impl Read for Brotli {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        // Asked once more after its end, it fails if it has bytes left; the file may have more.
        if n == 0 && !buf.is_empty() && (self.0.read(buf)? != 0 || self.0.get_mut().read(&mut [0])? != 0) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(n)
    }
}

/// Unpack `from`, to be saved as `name`, into `to`. `None` when it isn't what the header says, or
/// not whole: it is then kept as it came. `room(n)`: whether the drive has room for `n` more
/// bytes, asked now and then, since a small file can unpack to a very large one.
pub(crate) fn unpack(from: &Path, name: &str, how: &str, to: &Path, room: impl Fn(u64) -> bool) -> io::Result<Option<u64>> {
    const STEP: u64 = 64 << 20;
    if packed_by_name(name) {
        return Ok(None);
    }
    let mut start = [0; 2];
    if File::open(from)?.read_exact(&mut start).is_err() {
        return Ok(None);
    }
    let packed = io::BufReader::with_capacity(1 << 16, File::open(from)?);
    let mut plain: Box<dyn Read> = match how {
        "gzip" if start == [0x1f, 0x8b] => Box::new(flate2::bufread::MultiGzDecoder::new(packed)),
        // zlib's own first two bytes: its method, and a check of both.
        "deflate" if start[0] & 0x0f == 8 && u16::from_be_bytes(start) % 31 == 0 => Box::new(flate2::bufread::ZlibDecoder::new(packed)),
        "br" => Box::new(Brotli(brotli_decompressor::Decompressor::new(packed, 1 << 16))),
        _ => return Ok(None),
    };
    let mut out = File::create(to)?;
    let (mut buf, mut len, mut looked) = (vec![0; 1 << 16], 0u64, None);
    loop {
        let n = match plain.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(None),
        };
        if looked != Some(len / STEP) {
            looked = Some(len / STEP);
            if !room(STEP) {
                return Ok(None);
            }
        }
        out.write_all(&buf[..n])?;
        len += n as u64;
    }
    // A few bytes can be Brotli for nothing at all.
    if len == 0 && how == "br" {
        return Ok(None);
    }
    crate::disk::flush(&out)?;
    Ok(Some(len))
}
