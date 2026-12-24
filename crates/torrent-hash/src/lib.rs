//! The hashes librqbit checks torrents with.
//!
//! The crate this stands in for leaves them to AWS-LC, a C library that needs a C compiler for each system
//! reIDM is built for, and that ends the whole program at two of its own checks: a test of the processor's
//! clock as a source of randomness, and an environment variable (`OPENSSL_ia32cap`) with a bit the processor
//! doesn't have.

use sha2::Digest;

pub trait ISha1 {
    fn new() -> Self;
    fn update(&mut self, buf: &[u8]);
    fn finish(self) -> [u8; 20];
}

pub trait ISha256 {
    fn new() -> Self;
    fn update(&mut self, buf: &[u8]);
    fn finish(self) -> [u8; 32];

    fn finish_id32(self) -> [u8; 32]
    where
        Self: Sized,
    {
        self.finish()
    }
}

pub struct Sha1(sha1::Sha1);

impl ISha1 for Sha1 {
    fn new() -> Self {
        Sha1(sha1::Sha1::new())
    }

    fn update(&mut self, buf: &[u8]) {
        self.0.update(buf);
    }

    fn finish(self) -> [u8; 20] {
        self.0.finalize().into()
    }
}

pub struct Sha256(sha2::Sha256);

impl ISha256 for Sha256 {
    fn new() -> Self {
        Sha256(sha2::Sha256::new())
    }

    fn update(&mut self, buf: &[u8]) {
        self.0.update(buf);
    }

    fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn known_values() {
        let mut h = <Sha1 as ISha1>::new();
        h.update(b"a");
        h.update(b"bc");
        assert_eq!(hex(&h.finish()), "a9993e364706816aba3e25717850c26c9cd0d89d");
        let mut h = <Sha256 as ISha256>::new();
        h.update(b"abc");
        assert_eq!(hex(&h.finish_id32()), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
