use sha2::{Digest, Sha256};

/// Hashes length-prefixed fields so that ("ab","c") and ("a","bc") never collide.
pub struct KeyHasher(Sha256);

impl KeyHasher {
    pub fn new(domain: &str) -> Self {
        KeyHasher(Sha256::new()).field(domain)
    }

    pub fn field(mut self, bytes: impl AsRef<[u8]>) -> Self {
        let b = bytes.as_ref();
        self.0.update((b.len() as u64).to_le_bytes());
        self.0.update(b);
        self
    }

    pub fn finish(self) -> String {
        hex(&self.0.finalize())
    }
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 0xf) as usize] as char);
    }
    s
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Hashes a stream through `buf`, so memory stays at the buffer's size whatever the input's.
pub fn sha256_hex_reader(mut r: impl std::io::Read, buf: &mut [u8]) -> std::io::Result<String> {
    let mut h = Sha256::new();
    loop {
        match r.read(buf) {
            Ok(0) => return Ok(hex(&h.finalize())),
            Ok(n) => h.update(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

pub fn sha256_file(path: &std::path::Path) -> std::io::Result<String> {
    sha256_hex_reader(std::fs::File::open(path)?, &mut vec![0u8; 64 * 1024])
}
