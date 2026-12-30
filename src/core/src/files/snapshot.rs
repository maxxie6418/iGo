//! A snapshot records only parent runs, leaf names and types. Never import
//! caller-provided offsets, pinyin keys, tier or bitmap columns.
use super::*;
use std::io::{self, BufReader, BufWriter, Read, Write};

const MAGIC: &[u8; 8] = b"ISPF0001";
const MAX_BYTES: usize = 512 * 1024 * 1024;
const MAX_ROWS: usize = 8 * 1024 * 1024;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "文件目录缓存损坏或超出限制")
}

fn check(ok: bool) -> io::Result<()> {
    if ok { Ok(()) } else { Err(invalid()) }
}

// FNV-1a detects accidental corruption only. A syntactically valid snapshot
// cannot authorize a filesystem operation or grant access to a new root.
struct Digest(u64);
impl Digest {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }
    fn update(&mut self, data: &[u8]) {
        for &b in data {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100000001b3);
        }
    }
    fn send(&mut self, w: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
        self.update(bytes);
        w.write_all(bytes)
    }
    fn receive(&mut self, r: &mut impl Read, bytes: &mut [u8]) -> io::Result<()> {
        r.read_exact(bytes)?;
        self.update(bytes);
        Ok(())
    }
    fn number(&mut self, r: &mut impl Read) -> io::Result<usize> {
        let mut b = [0; 4];
        self.receive(r, &mut b)?;
        Ok(u32::from_le_bytes(b) as usize)
    }
}

impl Index {
    pub fn write_to<W: Write>(&self, writer: W) -> io::Result<()> {
        Self::write_parts(&[self], writer)
    }

    /// Encode a sharded root in the same format as a single index.
    pub fn write_parts<W: Write>(parts: &[&Index], writer: W) -> io::Result<()> {
        let count: usize = parts.iter().map(|p| p.len()).sum();
        let allocated: usize = parts.iter().map(|p| p.allocated_bytes()).sum();
        check(count <= MAX_ROWS && allocated <= MAX_BYTES)?;
        let mut w = BufWriter::with_capacity(64 * 1024, writer);
        let mut hash = Digest::new();
        w.write_all(MAGIC)?;
        hash.send(&mut w, &(count as u32).to_le_bytes())?;
        let mut base = 0u32;
        for part in parts {
            let mut start = 0;
            for group in &part.groups {
                hash.send(&mut w, &(base + group.end).to_le_bytes())?;
                hash.send(&mut w, &(group.parent.len() as u32).to_le_bytes())?;
                hash.send(&mut w, group.parent.as_bytes())?;
                for i in start..group.end as usize {
                    let name = part.name(i);
                    let meta = (name.len() as u16) << 1 | u16::from(part.is_dir(i));
                    hash.send(&mut w, &meta.to_le_bytes())?;
                    hash.send(&mut w, name.as_bytes())?;
                }
                start = group.end as usize;
            }
            base += part.len() as u32;
        }
        w.write_all(&hash.0.to_le_bytes())?;
        w.flush()
    }

    /// Reads one bounded, standalone snapshot. For a container of several
    /// indexes, pass a reader limited to this record's exact byte count.
    pub fn read_from<R: Read>(reader: R) -> io::Result<Self> {
        Ok(Self::read_parts(reader, MAX_ROWS)?
            .pop()
            .unwrap_or_default())
    }

    pub fn read_parts<R: Read>(reader: R, rows: usize) -> io::Result<Vec<Self>> {
        check(rows >= 1024)?;
        let mut parts = Vec::new();
        let mut base = 0;
        let mut allocated = 0;
        // Bound encoded input as well as decoded columns. A malformed stream
        // could repeat the same long parent run without growing the index.
        let mut r = BufReader::with_capacity(64 * 1024, reader.take(MAX_BYTES as u64 + 1));
        let mut hash = Digest::new();
        let mut b = [0; 8];
        r.read_exact(&mut b)?;
        check(&b == MAGIC)?;
        let count = hash.number(&mut r)?;
        check(count <= MAX_ROWS)?;
        // Grow only after reading bytes. A forged row count must not trigger
        // an up-front allocation of millions of entries.
        let mut db = Self::default();
        let mut parent = Vec::new();
        let mut name = [0u8; MAX_LEAF];
        while base + db.len() < count {
            let end = hash.number(&mut r)?;
            let size = hash.number(&mut r)?;
            check(end > base + db.len() && end <= count && (1..=MAX_PARENT).contains(&size))?;
            parent.resize(size, 0);
            hash.receive(&mut r, &mut parent)?;
            let path = Path::new(std::str::from_utf8(&parent).map_err(|_| invalid())?);
            for row in base + db.len()..end {
                let mut b = [0; 2];
                hash.receive(&mut r, &mut b)?;
                let meta = u16::from_le_bytes(b);
                let len = (meta >> 1) as usize;
                check((1..=MAX_LEAF).contains(&len))?;
                hash.receive(&mut r, &mut name[..len])?;
                db.add(
                    path,
                    std::str::from_utf8(&name[..len]).map_err(|_| invalid())?,
                    meta & 1 != 0,
                );
                check(base + db.len() == row + 1 && allocated + db.allocated_bytes() <= MAX_BYTES)?;
                if db.len() == rows {
                    db.compact();
                    allocated += db.allocated_bytes();
                    base += db.len();
                    parts.push(std::mem::take(&mut db));
                }
            }
        }
        r.read_exact(&mut b)?;
        check(
            hash.0 == u64::from_le_bytes(b) && r.read(&mut b[..1])? == 0 && r.get_ref().limit() > 0,
        )?;
        if !db.is_empty() {
            db.compact();
            parts.push(db);
        }
        Ok(parts)
    }
}
