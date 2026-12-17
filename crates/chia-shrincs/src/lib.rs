//! Plot Signer is an experimental stateful-only adaptation of [SHRINCS-B](https://github.com/BlockstreamResearch/shrincs).
//! Retains WOTS+C (16 base-256 digits summing to 2040) under a
//! one- or two-level hypertree. Stateful SHRINCS addresses, no fallback
//! root or stateless signatures. Unreviewed and incompatible with upstream.
//!
//! The caller allocates each leaf index at most once per depth and private key,
//! including across restarts. Retransmit the saved signature for retries.
//! Neither signing nor verification tracks used indices.

use chia_sha2::Sha256;
use chia_traits::{Error, Streamable, read_bytes};
use std::io::Cursor;
use std::ops::Deref;
use std::sync::OnceLock;

#[cfg(feature = "py-bindings")]
mod python;
#[cfg(feature = "serde")]
mod signature_serde;

const HEIGHT: usize = 8;
const LEAVES: usize = 1 << HEIGHT;
const N: usize = 16;
const CHAINS: usize = 16;
const TARGET: u16 = 2040;
type Node = [u8; N];
type Chains = [Node; CHAINS];

/// The complete private key is a uniformly random 16-byte seed.
pub type PrivateKey = [u8; N];
/// Public hash seed followed by the Merkle root.
pub type PublicKey = [u8; 2 * N];
const PROOF: usize = 2 + (CHAINS + HEIGHT) * N;
pub const ONE_BYTES: usize = 1 + PROOF;
pub const TWO_BYTES: usize = 2 + 2 * PROOF;

/// Raw signature payload. Its Streamable encoding prefixes the payload with
/// the number of tree levels (1 or 2).
#[cfg_attr(
    feature = "py-bindings",
    pyo3::pyclass(name = "ShrincsSignature", from_py_object),
    derive(chia_py_streamable_macro::PyStreamable)
)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Signature(Vec<u8>);

#[cfg(feature = "arbitrary")]
impl<'a> arbitrary::Arbitrary<'a> for Signature {
    fn arbitrary(input: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let len = if input.arbitrary()? {
            TWO_BYTES
        } else {
            ONE_BYTES
        };
        Ok(Self(input.bytes(len)?.to_vec()))
    }
}

impl TryFrom<Vec<u8>> for Signature {
    type Error = Error;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Error> {
        Self::check_size(bytes.len())?;
        Ok(Self(bytes))
    }
}

impl Signature {
    #[cfg(any(feature = "serde", feature = "py-bindings"))]
    fn from_hex(text: &str) -> Result<Self, Error> {
        let text = text
            .strip_prefix("0x")
            .or_else(|| text.strip_prefix("0X"))
            .unwrap_or(text);
        if text.len() > (1 + TWO_BYTES) * 2 {
            return Err(Error::InputTooLarge);
        }
        let wire = hex::decode(text).map_err(|_| Error::Custom("invalid hex".into()))?;
        Self::from_bytes(&wire)
    }

    fn check_size(len: usize) -> Result<(), Error> {
        match len {
            ONE_BYTES | TWO_BYTES => Ok(()),
            _ => Err(Error::Custom(format!(
                "invalid SHRINCS signature length {len}"
            ))),
        }
    }

    fn version(&self) -> u8 {
        match self.len() {
            ONE_BYTES => 1,
            TWO_BYTES => 2,
            _ => unreachable!("invalid signature length"),
        }
    }
}

impl Deref for Signature {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for Signature {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Streamable for Signature {
    fn update_digest(&self, digest: &mut Sha256) {
        digest.update([self.version()]);
        digest.update(self.as_ref());
    }

    fn stream(&self, out: &mut Vec<u8>) -> chia_traits::Result<()> {
        out.push(self.version());
        out.extend_from_slice(self);
        Ok(())
    }

    fn parse<const TRUSTED: bool>(input: &mut Cursor<&[u8]>) -> chia_traits::Result<Self> {
        let len = match u8::parse::<TRUSTED>(input)? {
            1 => ONE_BYTES,
            2 => TWO_BYTES,
            _ => return Err(Error::InvalidEnum),
        };
        Ok(Self(read_bytes(input, len)?.to_vec()))
    }
}

#[derive(Clone, Copy)]
pub enum Levels {
    One,
    Two,
}

/// The tree depth and public index of a one-time signing key.
///
/// **Never reuse a leaf with the same private seed.** Reuse can expose more
/// of the one-time key and allow an attacker to forge signatures.
/// `Leaf::One(i)` and `Leaf::Two(i)` select independent keys.
#[derive(Clone, Copy)]
pub enum Leaf {
    One(u8),
    Two(u16),
}

// Port of BlockstreamResearch/shrincs at 7643d953 (CC0), address.cpp,
// hash.cpp and wots_c.cpp. See README.md for the hypertree adaptation.
const SF_WOTS_HASH: u32 = 0;
const SF_WOTS_PK: u32 = 1;
const SF_TREE: u32 = 2;
const SF_WOTS_GRIND: u32 = 3;
const SF_H_MSG: u32 = 4;
const SF_WOTS_PRF: u32 = 5;

struct Hashes {
    public_seed: Node,
    prefix: Sha256,
}

impl Hashes {
    fn new(public_seed: Node, layer: u32, tree: u32) -> Self {
        // Padded PK.seed, then the 32-bit layer and 96-bit tree address.
        let mut prefix = Sha256::new();
        prefix.update(public_seed);
        prefix.update([0; 48]);
        prefix.update(layer.to_be_bytes());
        prefix.update([0; 8]);
        prefix.update(tree.to_be_bytes());
        Self {
            public_seed,
            prefix,
        }
    }

    fn node(&self, address: [u32; 4], fields: &[&[u8]]) -> Node {
        let mut hash = self.prefix.clone();
        hash.update(address.map(u32::to_be_bytes).as_flattened());
        for field in fields {
            hash.update(field);
        }
        hash.finalize()[..N].try_into().unwrap()
    }

    fn secrets(&self, seed: &Node, index: u8) -> Chains {
        std::array::from_fn(|i| self.node([SF_WOTS_PRF, index.into(), i as u32, 0], &[seed]))
    }

    fn advance(&self, index: u8, chains: &mut Chains, from: Node, to: Node) {
        for (i, value) in chains.iter_mut().enumerate() {
            for step in from[i]..to[i] {
                *value = self.node(
                    [SF_WOTS_HASH, index.into(), i as u32, step.into()],
                    &[value],
                );
            }
        }
    }

    fn leaf(&self, index: u8, chains: &Chains) -> Node {
        self.node([SF_WOTS_PK, index.into(), 0, 0], &[chains.as_flattened()])
    }

    // Convert heap position to xmss.cpp's height and index within the level.
    fn parent(&self, position: usize, left: &Node, right: &Node) -> Node {
        let depth = position.ilog2();
        let index = position - (1 << depth);
        self.node(
            [SF_TREE, 0, HEIGHT as u32 - depth, index as u32],
            &[left, right],
        )
    }

    // One value randomizes the message and selects a WOTS+C candidate.
    // The verifier evaluates only the value carried in the signature.
    fn digits(&self, index: u8, root: &Node, message: &[u8], r: &[u8]) -> Option<Node> {
        let digest = self.node([SF_H_MSG, 0, 0, 0], &[r, root, message]);
        let digits = self.node([SF_WOTS_GRIND, index.into(), 0, 0], &[&digest]);
        (digits.iter().copied().map(u16::from).sum::<u16>() == TARGET).then_some(digits)
    }
}

/// Both depths use independent public seeds and disjoint one-time keys.
#[cfg_attr(feature = "py-bindings", pyo3::pyclass(frozen, name = "ShrincsSigner"))]
pub struct Signer {
    seed: PrivateKey,
    one: OnceLock<Tree>,
    two: OnceLock<Tree>,
}

impl Signer {
    pub fn generate() -> Self {
        Self::from_seed(rand::random())
    }

    pub fn from_seed(seed: PrivateKey) -> Self {
        Self {
            seed,
            one: OnceLock::new(),
            two: OnceLock::new(),
        }
    }

    /// The 16-byte seed is the signer's complete private key. Keep it secret.
    ///
    /// Anyone with the seed can restore the signer with [`Self::from_seed`] and sign
    /// messages. Store the leaf allocations for each depth alongside the seed.
    pub fn seed(&self) -> &PrivateKey {
        &self.seed
    }

    fn top(&self, levels: Levels) -> &Tree {
        let (cache, label, layer): (_, &[u8], _) = match levels {
            Levels::One => (&self.one, b"Plot Signer PK.seed", 0),
            Levels::Two => (&self.two, b"Plot Signer PK.seed 2", 1),
        };
        cache.get_or_init(|| {
            let mut hash = Sha256::new();
            hash.update(label);
            hash.update(self.seed);
            Tree::new(
                &self.seed,
                Hashes::new(hash.finalize()[..N].try_into().unwrap(), layer, 0),
            )
        })
    }

    pub fn public_key(&self, levels: Levels) -> PublicKey {
        let top = self.top(levels);
        let mut key = [0; 2 * N];
        key[..N].copy_from_slice(&top.hashes.public_seed);
        key[N..].copy_from_slice(top.root());
        key
    }

    /// Sign a message with an unused [`Leaf`].
    ///
    /// **Never reuse a leaf with the same private seed, even for the same message.**
    /// Signing is randomized, so a second signature can reveal additional hash
    /// chain values and let an attacker forge signatures without knowing the seed.
    ///
    /// The signer does not track usage. Record the leaf as used before signing,
    /// across all signers and restarts. For retries, resend the saved signature.
    pub fn sign(&self, leaf: Leaf, message: &[u8]) -> Result<Signature, SignError> {
        self.sign_from(leaf, message, rand::random())
    }

    fn sign_from(&self, leaf: Leaf, message: &[u8], start: u16) -> Result<Signature, SignError> {
        match leaf {
            Leaf::One(index) => {
                let top = self.top(Levels::One);
                let mut sig = vec![index];
                sig.extend(top.proof(&self.seed, index, top.root(), message, start)?);
                Ok(Signature(sig))
            }
            Leaf::Two(index) => {
                let [high, low] = index.to_be_bytes();
                let top = self.top(Levels::Two);
                let lower = Tree::new(
                    &self.seed,
                    Hashes::new(top.hashes.public_seed, 0, high.into()),
                );
                let mut sig = index.to_be_bytes().to_vec();
                sig.extend(lower.proof(&self.seed, low, top.root(), message, start)?);
                // Each upper leaf certifies exactly one lower root. Always
                // reproduce the same proof, even across process restarts.
                sig.extend(top.proof(&self.seed, high, top.root(), lower.root(), 0)?);
                Ok(Signature(sig))
            }
        }
    }
}

struct Tree {
    hashes: Hashes,
    // Binary heap numbering. Root at 1, leaves at 256..512.
    tree: Vec<Node>,
}

impl Tree {
    fn new(seed: &PrivateKey, hashes: Hashes) -> Self {
        let mut tree = vec![[0; N]; 2 * LEAVES];
        for index in 0..=u8::MAX {
            let mut chains = hashes.secrets(seed, index);
            hashes.advance(index, &mut chains, [0; CHAINS], [255; CHAINS]);
            tree[LEAVES + usize::from(index)] = hashes.leaf(index, &chains);
        }
        for pos in (1..LEAVES).rev() {
            tree[pos] = hashes.parent(pos, &tree[pos * 2], &tree[pos * 2 + 1]);
        }
        Self { hashes, tree }
    }

    fn root(&self) -> &Node {
        &self.tree[1]
    }

    fn proof(
        &self,
        seed: &PrivateKey,
        index: u8,
        public_root: &Node,
        message: &[u8],
        start: u16,
    ) -> Result<[u8; PROOF], SignError> {
        let mut pos = LEAVES + usize::from(index);
        let (r, digits) = (0..=u16::MAX)
            .find_map(|offset| {
                let r = start.wrapping_add(offset).to_be_bytes();
                self.hashes
                    .digits(index, public_root, message, &r)
                    .map(|d| (r, d))
            })
            .ok_or(SignError::CounterExhausted)?;

        let mut chains = self.hashes.secrets(seed, index);
        self.hashes.advance(index, &mut chains, [0; CHAINS], digits);
        let mut sig = [0; PROOF];
        sig[..2].copy_from_slice(&r);
        let (values, path) = sig[2..].split_at_mut(CHAINS * N);
        values.copy_from_slice(chains.as_flattened());
        for sibling in path.chunks_exact_mut(N) {
            sibling.copy_from_slice(&self.tree[pos ^ 1]);
            pos /= 2;
        }
        Ok(sig)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SignError {
    CounterExhausted,
}

/// Reject malformed lengths before decoding any fields.
pub fn verify(key: &PublicKey, message: &[u8], signature: &[u8]) -> bool {
    let seed = key[..N].try_into().unwrap();
    let root = key[N..].try_into().unwrap();
    let recovered = match signature.len() {
        ONE_BYTES => recover(
            &Hashes::new(seed, 0, 0),
            signature[0],
            root,
            message,
            &signature[1..],
        ),
        TWO_BYTES => {
            let high = signature[0];
            let low = signature[1];
            let (lower, upper) = signature[2..].split_at(PROOF);
            let Some(child) = recover(
                &Hashes::new(seed, 0, high.into()),
                low,
                root,
                message,
                lower,
            ) else {
                return false;
            };
            recover(&Hashes::new(seed, 1, 0), high, root, &child, upper)
        }
        _ => return false,
    };
    recovered.as_ref() == Some(root)
}

fn recover(hashes: &Hashes, index: u8, root: &Node, message: &[u8], proof: &[u8]) -> Option<Node> {
    let digits = hashes.digits(index, root, message, &proof[..2])?;
    let (values, path) = proof[2..].split_at(CHAINS * N);
    let mut chains = [[0; N]; CHAINS];
    chains.as_flattened_mut().copy_from_slice(values);
    hashes.advance(index, &mut chains, digits, [255; CHAINS]);
    let mut node = hashes.leaf(index, &chains);
    let mut pos = LEAVES + usize::from(index);
    for sibling in path.as_chunks::<N>().0 {
        node = if pos.is_multiple_of(2) {
            hashes.parent(pos / 2, &node, sibling)
        } else {
            hashes.parent(pos / 2, sibling, &node)
        };
        pos /= 2;
    }
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256(bytes: &[u8]) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(bytes);
        hash.finalize()
    }

    #[test]
    fn signature_wire_format() {
        for (tag, len) in [(1, ONE_BYTES), (2, TWO_BYTES)] {
            let sig = Signature::try_from(vec![0xab; len]).unwrap();
            let mut wire = vec![0xab; len + 1];
            wire[0] = tag;
            assert_eq!(sig.to_bytes().unwrap(), wire);
            assert_eq!(sig.hash(), sha256(&wire));
            assert_eq!(Signature::from_bytes(&wire).unwrap(), sig);
            assert_eq!(Signature::from_bytes_unchecked(&wire).unwrap(), sig);
            assert_eq!(Signature::from_bytes(&wire[..len]), Err(Error::EndOfBuffer));

            wire.push(0xfe);
            assert_eq!(Signature::from_bytes(&wire), Err(Error::InputTooLarge));
            let mut cursor = Cursor::new(wire.as_slice());
            assert_eq!(Signature::parse::<false>(&mut cursor).unwrap(), sig);
            assert_eq!(u8::parse::<false>(&mut cursor).unwrap(), 0xfe);
        }
    }

    #[test]
    fn rejects_invalid_signature_lengths_and_versions() {
        for len in [
            0,
            ONE_BYTES - 1,
            ONE_BYTES + 1,
            TWO_BYTES - 1,
            TWO_BYTES + 1,
        ] {
            assert!(Signature::try_from(vec![0; len]).is_err());
        }
        assert_eq!(Signature::from_bytes(&[]), Err(Error::EndOfBuffer));
        for tag in [0, 3, 255] {
            assert_eq!(Signature::from_bytes(&[tag]), Err(Error::InvalidEnum));
            assert_eq!(
                Signature::from_bytes_unchecked(&[tag]),
                Err(Error::InvalidEnum)
            );
        }
    }

    #[test]
    fn reference_vectors_and_all_indices_out_of_order() {
        let signer = Signer::from_seed(std::array::from_fn(|i| i as u8));
        let key = signer.public_key(Levels::One);
        assert_eq!(
            hex::encode(key),
            "efd16dbd0c62a84ac363460e39ad59f42ffb3b74204e4cce61f4f80fe019bdbe"
        );
        for index in (0..=u8::MAX).rev() {
            let sig = match index {
                0 | 255 => signer.sign_from(Leaf::One(index), b"abc", 899),
                _ => signer.sign(Leaf::One(index), b"abc"),
            }
            .unwrap();
            assert_eq!(sig.len(), 387);
            assert_eq!(sig[0], index);
            assert!(verify(&key, b"abc", &sig));
            if index == 0 {
                assert_eq!(
                    hex::encode(sha256(&sig)),
                    "439cf30fae730b485cd569d217b96b345b3a38087753e7817b92efad84410508"
                );
            } else if index == 255 {
                assert_eq!(
                    hex::encode(sha256(&sig)),
                    "681844bc2b1527fedb62af0d97df97d64e041b431e1c13a1700e276e737a4009"
                );
            }
        }
    }

    #[test]
    fn signing_counter_wraps_around() {
        let signer = Signer::from_seed(std::array::from_fn(|i| i as u8));
        let sig = signer.sign_from(Leaf::One(0), b"abc", u16::MAX).unwrap();
        // For this seed, leaf, and message, the first valid counter after 0xffff is 0x02df.
        assert_eq!(sig[1..3], [0x02, 0xdf]);
        assert!(verify(&signer.public_key(Levels::One), b"abc", &sig));
    }

    #[test]
    fn two_levels_and_length_dispatch() {
        let seed = std::array::from_fn(|i| i as u8);
        let signer = Signer::from_seed(seed);
        let key = signer.public_key(Levels::Two);
        assert_eq!(
            hex::encode(key),
            "b11464d27b6f5381f02a5daecf70ac744d6840672fee85b8e4d0cd649a5a9c4d"
        );
        let sig = signer.sign_from(Leaf::Two(0x1234), b"abc", 899).unwrap();
        assert_eq!(sig.len(), 774);
        assert_eq!(
            hex::encode(sha256(&sig)),
            "29c89c5076c728a3af91e5b2c211041e830d908ea0511ffefc2d30c1bd76379e"
        );
        assert!(verify(&key, b"abc", &sig));
        assert!(!verify(&key, b"abcd", &sig));
        assert!(!verify(&signer.public_key(Levels::One), b"abc", &sig));
        assert!(!verify(
            &key,
            b"abc",
            &signer.sign(Leaf::One(0x34), b"abc").unwrap()
        ));
        for offset in [0, 1, 2, 4, 260, 388, 390, 646, 773] {
            let mut changed = sig.to_vec();
            changed[offset] ^= 1;
            assert!(!verify(&key, b"abc", &changed));
        }
        for len in [387, 388, 772, 773, 775] {
            let mut changed = sig.to_vec();
            changed.resize(len, 0);
            assert!(!verify(&key, b"abc", &changed));
        }

        let other = Signer::from_seed(*signer.seed())
            .sign(Leaf::Two(0x12ff), b"different")
            .unwrap();
        assert!(verify(&key, b"different", &other));
        assert_eq!(&sig[388..], &other[388..]);
        for index in [0, 255, 256, u16::MAX] {
            let mut proof = signer.sign(Leaf::Two(index), b"abc").unwrap().to_vec();
            assert_eq!(proof[..2], index.to_be_bytes());
            assert!(verify(&key, b"abc", &proof));
            proof[388..].copy_from_slice(&sig[388..]);
            assert!(!verify(&key, b"abc", &proof));
        }
    }

    #[test]
    fn rejects_modified_inputs() {
        let signer = Signer::generate();
        let key = signer.public_key(Levels::One);
        let sig = signer.sign(Leaf::One(42), b"").unwrap();
        assert!(verify(&key, b"", &sig));
        assert!(!verify(&key, b"x", &sig));
        for offset in [0, 16] {
            let mut changed = key;
            changed[offset] ^= 1;
            assert!(!verify(&changed, b"", &sig));
        }
        for offset in [0, 1, 2, 3, 259, 386] {
            let mut changed = sig.to_vec();
            changed[offset] ^= 1;
            assert!(!verify(&key, b"", &changed));
        }
        assert!(!verify(&key, b"", &[]));
        assert!(!verify(&key, b"", &sig[..386]));
        assert!(!verify(&key, b"", &[0; 388]));
    }
}
