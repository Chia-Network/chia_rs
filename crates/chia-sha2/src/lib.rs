#[cfg(not(feature = "openssl"))]
use sha2::Digest;

#[derive(Default, Clone)]
pub struct Sha256 {
    #[cfg(feature = "openssl")]
    ctx: openssl::sha::Sha256,

    #[cfg(not(feature = "openssl"))]
    ctx: sha2::Sha256,
}

impl Sha256 {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn update(&mut self, buf: impl AsRef<[u8]>) {
        self.ctx.update(buf.as_ref());
    }
    /// Return the digest and reset the hasher for a new message.
    pub fn finalize_reset(&mut self) -> [u8; 32] {
        #[cfg(feature = "openssl")]
        {
            std::mem::take(&mut self.ctx).finish()
        }
        #[cfg(not(feature = "openssl"))]
        {
            self.ctx.finalize_reset().into()
        }
    }
    pub fn finalize(self) -> [u8; 32] {
        #[cfg(feature = "openssl")]
        {
            self.ctx.finish()
        }
        #[cfg(not(feature = "openssl"))]
        {
            self.ctx.finalize().into()
        }
    }
}

#[test]
fn test_sha256() {
    // https://www.di-mgt.com.au/sha_testvectors.html

    let output = &[
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
        0x15, 0xad,
    ];

    let mut ctx = Sha256::new();
    ctx.update([0x61, 0x62, 0x63]);
    assert_eq!(&ctx.finalize().as_slice(), output);

    let mut ctx = Sha256::new();
    ctx.update([0x61]);
    ctx.update([0x62]);
    ctx.update([0x63]);
    assert_eq!(&ctx.finalize().as_slice(), output);

    let mut ctx = Sha256::new();
    ctx.update([0x61, 0x62]);
    ctx.update([0x63]);
    assert_eq!(&ctx.finalize().as_slice(), output);

    let mut ctx = Sha256::new();
    ctx.update([0x61]);
    ctx.update([0x62, 0x63]);
    assert_eq!(&ctx.finalize().as_slice(), output);
}

#[test]
fn test_finalize_reset() {
    let data = [0x42; 1024];
    let mut hasher = Sha256::new();
    for message in [
        &b"abc"[..],
        &[],
        &data[..55],
        &data[..56],
        &data[..63],
        &data[..64],
        &data[..65],
        &data[..],
        &[],
        &b"abc"[..],
    ] {
        let mut expected = Sha256::new();
        expected.update(message);
        let (first, second) = message.split_at(message.len() / 2);
        hasher.update(first);
        hasher.update(second);
        assert_eq!(hasher.finalize_reset(), expected.finalize());
    }
    assert_eq!(hasher.finalize(), Sha256::new().finalize());
}
