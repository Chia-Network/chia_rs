# Plot Signer

This reference ports [Blockstream SHRINCS](https://github.com/BlockstreamResearch/shrincs/blob/7643d9530c568f8671b21b9502e51bd9722b2e8d/README.md)
at `7643d953` (CC0). It uses the [B32 parameters](https://github.com/BlockstreamResearch/shrincs/blob/7643d9530c568f8671b21b9502e51bd9722b2e8d/include/constants.h)
and the external, stateful mode of [WOTS+C](https://github.com/BlockstreamResearch/shrincs/blob/7643d9530c568f8671b21b9502e51bd9722b2e8d/src/wots_c.cpp)
(`sf=true`, `is_internal=false`). A single 16-bit randomizer/counter replaces
the upstream 32-byte randomizer and four-byte counter. The tree, addresses
and chain construction are unchanged from the earlier 421-byte profile.

**Security caveat.** A 16-bit field has only 65,536 candidates and the
sum condition narrows that set further. The search space for a valid sum
and the unpredictability of randomized message hashing are separate issues.
This change reduces the latter substantially. Use fresh keys for this profile
and do not reuse leaves across formats.

Use one or two layers of the [balanced XMSS tree](https://github.com/BlockstreamResearch/shrincs/blob/7643d9530c568f8671b21b9502e51bd9722b2e8d/src/xmss.cpp)
with height eight per layer. Use stateful WOTS+C leaves and `SF_TREE` for parents.
This replaces the variable-depth UXMSS tree. Each layer contributes one index byte. Omit the
stateless sibling and use the XMSS root directly as PK.root. This
stateful-only profile is experimental, unaudited and wire
incompatible with full SHRINCS.

## Running the reference

Run `cargo test --release` here to check all 256 leaves and the reference vectors.
The Rust library accepts raw message bytes.

```rust
use chia_shrincs::{Leaf, Levels, Signature, Signer, verify};
use chia_traits::Streamable;

let signer = Signer::generate();
let one = signer.public_key(Levels::One);
let short = signer.sign(Leaf::One(42), b"abc").unwrap();
let wire = short.to_bytes().unwrap();
let decoded = Signature::from_bytes(&wire).unwrap();
assert!(verify(&one, b"abc", &decoded));

let two = signer.public_key(Levels::Two);
let long = signer.sign(Leaf::Two(0x1234), b"abc").unwrap();
assert!(verify(&two, b"abc", &long));
```

In Rust, `signer.seed()` borrows the private seed. Save those 16 bytes and pass
the saved array to `Signer::from_seed` to restore the signer.
In Python, `ShrincsSigner.generate()` creates a signer. Its `seed` property
returns a `chia_rs.sized_bytes.bytes16` that you can pass to `ShrincsSigner(seed)`
to restore it. Keep the seed private and persist the used leaf indices alongside it.
Reserve each index once per seed and depth before signing.

```python
from chia_rs import ShrincsSigner

signer = ShrincsSigner.generate()
key = signer.public_key(levels=2)
signature = signer.sign(levels=2, index=0x1234, message=b"abc")
assert signature.verify(key, b"abc")
```

## Encoding

All inputs are byte strings. Concatenation adds no framing. Integers are
unsigned, big-endian and one byte unless specified. The public key is a
16-byte public seed P followed by the 16-byte top root. Choose the depth
when registering the public key. The same private seed gives distinct
public keys at different depths. Verification infers depth solely from
raw signature length and rejects every other length.

| Levels | Signatures per key |  Index | Proofs in wire order | Raw bytes |
| -----: | -----------------: | -----: | -------------------- | --------: |
|      1 |                256 |  uint8 | message              |       387 |
|      2 |             65,536 | uint16 | message, lower root  |       774 |

`Signature` wraps the raw bytes. Its Streamable encoding starts with a single
version byte, followed immediately by the raw payload. Version `0x01` carries
387 bytes (388 total), and version `0x02` carries 774 bytes (775 total).
Use `Signature::try_from(vec)` for a raw payload and `Signature::from_bytes`
for a Streamable encoding.

The `py-bindings` feature exposes `chia_rs.ShrincsSignature` in the Python
wheel. Construct it with `ShrincsSignature(raw_payload)`, serialize with
`bytes(signature)`, and deserialize with `ShrincsSignature.from_bytes(wire)`.

The raw signature starts with the entire big-endian index. Each subsequent
386-byte proof uses these relative offsets.

| Offset | Bytes | Contents                              |
| -----: | ----: | ------------------------------------- |
|      0 |     2 | Randomizer/counter R                  |
|      2 |   256 | Sixteen 16-byte chain values in order |
|    258 |   128 | Eight 16-byte siblings, bottom up     |

Define T(t,k,a,b; data...) as the first 16 bytes of
SHA-256(P || 48 zero bytes || ADRS || data...). The 32-byte ADRS is
uint32(layer) || uint96(tree) || uint32(t) || uint32(k) || uint32(a) ||
uint32(b). For one level, layer and tree are zero. For two levels, the
top tree uses (1, 0) and the lower tree uses (0, high index byte).
All hashes in a proof use that tree's address.

## Key generation

The entire private key is a uniformly random 16-byte SK.seed. Pass these
bytes to `Signer::from_seed`. Derive P as the first 16 bytes of
SHA-256(ASCII(label) || SK.seed), with no trailing NUL. The label is
`Plot Signer PK.seed` for one level and `Plot Signer PK.seed 2` for two.
This separates one-time keys even at layer 0, tree 0.
P is carried in the public key. For each leaf i from 0 through 255 and
chain j from 0 through 15, compute

```text
X[i,j,0]   = T(5,i,j,0; SK.seed)
X[i,j,s+1] = T(0,i,j,s; X[i,j,s])     for s = 0..254
A[0,i]     = T(1,i,0,0; X[i,0,255], ..., X[i,15,255])
A[h,p]     = T(2,0,h,p; A[h-1,2p], A[h-1,2p+1])
```

At each height h from 1 through 8, p ranges from 0 through 2^(8-h) − 1.
Each tree root is A[8,0]. Only the top tree is needed to derive the public
key. The reference caches the top tree per depth and recomputes the selected
lower tree on demand.

## Signing

**Never reuse a leaf index for the same private seed and tree depth, even
for the same message.** Each index selects a one-time WOTS+C signing key.
Signing is randomized, so a second signature can reveal additional hash chain
values and let an attacker forge signatures without knowing the private seed.

The signer does not track usage. Record each index as used before signing
and keep that record across restarts and concurrent signers. For retries,
resend the saved signature. Retire the public key when all indices are used.

For one level, sign the message at leaf i given by the single index byte.
For two levels, split the index into high and low bytes. Sign the message
at leaf low of lower tree high. Sign that tree's root at leaf high of the
top tree. Use the following procedure for each proof, with M the message
or the lower root respectively. PK.root is always the public top root.

```text
start = uniform random uint16 for the message, zero for the lower root
R = uint16((start + offset) mod 65536)
D = T(4,0,0,0; R, PK.root, M)
d = T(3,i,0,0; D)
```

The upper proof must be identical for all messages in the same lower tree.
Always start that search at zero to avoid releasing different chain values
for the same upper leaf. If that search fails, the entire lower tree is
unavailable. Draw a fresh start for each message proof.

Try offsets 0 through 65535, recomputing D and d each time. Stop at the
first d whose 16 bytes sum to 2040. If all candidates fail, return
CounterExhausted and leave the reserved index consumed.
Emit R and X[i,j,d[j]] for j from 0 through 15. For h from 0 through 7,
append A[h,(i >> h) XOR 1].

## Verification

Process proofs in wire order. For two levels, the root recovered from
the first proof becomes M for the second. For each proof, recompute D and d once using the supplied key,
message, index and R. Reject if the sum is not 2040. The verifier does
not need the private starting value or the offset.
Equal sums mean changing the digit vector must decrease at least one digit.

Advance each supplied chain value using steps d[j] through 254 inclusive
(zero steps for 255). Hash the resulting endpoints with type 1 as above.
Starting at p = i, combine the current node with each successive sibling
using type 2, height h from 1 through 8 and parent index floor(p/2). The current node goes on the left
for even p and on the right for odd p. Set p to the parent position.
Accept exactly when the last proof recovers the public root.

## Reference vectors

SK.seed is 00 through 0f. M is hex 616263. The test fixes start to 899
(0x0383) for each message proof. An independent Python hashlib
implementation produced the following vectors.

```text
two levels, public key
b11464d27b6f5381f02a5daecf70ac744d6840672fee85b8e4d0cd649a5a9c4d
SHA-256(signature), index = 0x1234
29c89c5076c728a3af91e5b2c211041e830d908ea0511ffefc2d30c1bd76379e

one level, public key
efd16dbd0c62a84ac363460e39ad59f42ffb3b74204e4cce61f4f80fe019bdbe
SHA-256(signature), i = 255, R = 04f6
681844bc2b1527fedb62af0d97df97d64e041b431e1c13a1700e276e737a4009
SHA-256(signature), i = 0, R = 0792
439cf30fae730b485cd569d217b96b345b3a38087753e7817b92efad84410508
signature, i = 0 (hex, concatenate lines)
00079259b8b04302ea7150d8c8a72ee73d6cf96a5016091847a4f54f3727ede9
f247e104b9cd1699abbae0c23707a779e6c20cc73e026be70ade84cb67df6b94
fc28272757fafddc9a2e1dee62bb11d9f100cd1282bf5bab2329d49118e1acbe
47e58b0e91a912e224f289aaaae7c5ed60f0a4988f2a4090da55047bd7c1ea08
06a6695348b245c2d6d5fa8ba64d09b180bd2d92fe234ea9c17c59cb287872fb
021e38e3a5795e1e5f82cd31539d8ff0eaa4d0050e417e456fac4e9ee5decd5e
a762042a2a70a74ff99833538b10a8325fc5469a9ae9f8777e55bd6219219306
7aa7d7959e366e093c54bddc74563333fd238c9ff3c10b6bd5a05ce8b5baca83
3f322fb9c858501eec8c38aab4d9d41dcc329834ae0b874a97ab05ee466ed2d4
91233695ccef52d6e481695ff51661cc5f8c38dc9f5e29c44c8ecbc08c9b5393
6d390078dcc7b2bf30c89766a52158715063f025ced50644dd5a27c9bdb6131c
1b2f19aa26c356b5d36f5c069449f5d98da81e83b02fa4e84be03dcf19cd0753
d13ac1
```
