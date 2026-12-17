// SPDX-License-Identifier: MIT
// Copyright (c) The Bitcoin Core developers
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//
// Vectors vendored from Bitcoin Core src/test/data/blockfilters.json
// (basic filter, BIP 158 test vectors).
// Source:
// https://raw.githubusercontent.com/bitcoin/bitcoin/65800c81b1aa85d1e5f4b0a9d515891d38cc1d15/src/test/data/blockfilters.json
// (file last changed in Core commit
// c7efb652f3543b001b4dd22186a354605b14f47e, 2019-04-06; sha256 of the file
// d9049756f744e561b882a8eff507582fb7cd74ed9cf5542bdac58257449ee2a2).
// Bitcoin Core is MIT licensed (Copyright (c) The Bitcoin Core developers).
// Element sets were derived from the raw blocks in the JSON by the Core rules
// (non-empty output scripts not starting with OP_RETURN, plus non-empty
// previous output scripts, deduplicated); only the derived element sets, block
// hashes and the expected filter bytes are vendored, not the raw blocks. Every
// vector was checked to reproduce the expected filter bytes.

pub(crate) struct CoreVector {
    pub height: u32,
    pub block_hash: &'static str,
    pub note: &'static str,
    pub filter: &'static str,
    pub elements: &'static [&'static str],
}

pub(crate) const CORE_VECTORS: &[CoreVector] = &[
    CoreVector {
        height: 0,
        block_hash: "000000000933ea01ad0ee984209779baaec3ced90fa3f408719526f8d77f4943",
        note: "Genesis block",
        filter: "019dfca8",
        elements: &[
            "4104678afdb0fe5548271967f1a67130b7105cd6a828e03909a67962e0ea1f61deb649f6bc3f4cef38c4f35504e51ec112de5c384df7ba0b8d578a4c702b6bf11d5fac",
        ],
    },
    CoreVector {
        height: 2,
        block_hash: "000000006c02c8ea6e4ff69651f7fcde348fb9d557a06e6957b65552002a7820",
        note: "",
        filter: "0174a170",
        elements: &["21038a7f6ef1c8ca0c588aa53fa860128077c9e6c11e6830f4d7ee4e763a56b7718fac"],
    },
    CoreVector {
        height: 3,
        block_hash: "000000008b896e272758da5297bcd98fdc6d97c9b765ecec401e286dc1fdbe10",
        note: "",
        filter: "016cf7a0",
        elements: &["2103f6d9ff4c12959445ca5549c811683bf9c88e637b222dd2e0311154c4c85cf423ac"],
    },
    CoreVector {
        height: 15_007,
        block_hash: "0000000038c44c703bae0f98cdd6bf30922326340a5996cc692aaae8bacf47ad",
        note: "Tx has non-standard OP_RETURN output followed by opcodes",
        filter: "013c3710",
        elements: &["2103f268e9ae07e0f8cb2f6e901d87c510d650b97230c0365b021df8f467363cafb1ac"],
    },
    CoreVector {
        height: 49_291,
        block_hash: "0000000018b07dca1b28b4b5a119f6d6e71698ce1ed96f143f54179ce177a19c",
        note: "Tx pays to empty output script",
        filter: "0afbc2920af1b027f31f87b592276eb4c32094bb4d3697021b4c6380",
        elements: &[
            "2102971dd6034ed0cf52450b608d196c07d6345184fcb14deb277a6b82d526a6163dac",
            "512103b9d1d0e2b4355ec3cdef7c11a5c0beff9e8b8d8372ab4b4e0aaf30e80173001951ae",
            "52210279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f8179821021d69e2b68c3960903b702af7829fadcd80bd89b158150c85c4a75b2c8cb9c39452ae",
            "52210279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f8179821022adb62335f41eb4e27056ac37d462cda5ad783fa8e0e526ed79c752475db285d52ae",
            "522102a7ae1e0971fc1689bd66d2a7296da3a1662fd21a53c9e38979e0f090a375c12d21022adb62335f41eb4e27056ac37d462cda5ad783fa8e0e526ed79c752475db285d52ae",
            "5221033423007d8f263819a2e42becaaf5b06f34cb09919e06304349d950668209eaed21021d69e2b68c3960903b702af7829fadcd80bd89b158150c85c4a75b2c8cb9c39452ae",
            "522103f1848b40621c5d48471d9784c8174ca060555891ace6d2b03c58eece946b1a9121020ee5d32b54d429c152fdc7b1db84f2074b0564d35400d89d11870f9273ec140c52ae",
            "76a91445db0b779c0b9fa207f12a8218c94fc77aff504588ac",
            "76a9149144761ebaccd5b4bbdc2a35453585b5637b2f8588ac",
            "76a914f4fa1cc7de742d135ea82c17adf0bb9cf5f4fb8388ac",
        ],
    },
    CoreVector {
        height: 180_480,
        block_hash: "00000000fd3ceb2404ff07a785c7fdcc76619edc8ed61bd25134eaa22084366a",
        note: "Tx spends from empty output script",
        filter: "0db414c859a07e8205876354a210a75042d0463404913d61a8e068e58a3ae2aa080026",
        elements: &[
            "2102e769e60137a4df6b0df8ebd387cca44c4c57ae74cc0114a8e8317c8f3bfd85e9ac",
            "2103bb52138972c48a132fc1f637858c5189607dd0f7fe40c4f20f6ad65f2d389ba4ac",
            "76a914001fa7459a6cfc64bdc178ba7e7a21603bb2568f88ac",
            "76a9142903b138c24be9e070b3e73ec495d77a204615e788ac",
            "76a9142a0307cd925dbb66b534c4db33003dd18c57015788ac",
            "76a91433a1941fd9a37b9821d376f5a51bd4b52fa50e2888ac",
            "76a9143b8d051d37a07ea1042067e93efe63dbf73920b988ac",
            "76a9146d10f3f592699265d10b106eda37c3ce793f7a8588ac",
            "76a9147779b7fba1c1e06b717069b80ca170e8b04458a488ac",
            "76a914797fb8777d7991d8284d88bfd421ce520f0f843188ac",
            "76a914ae19d27efe12f5a886dc79af37ad6805db6f922d88ac",
            "76a914e4374e8155d0865742ca12b8d4d14d41b57d682f88ac",
            "76a914f6039952bc2b307aeec5371bfb96b66078ec17f688ac",
        ],
    },
    CoreVector {
        height: 926_485,
        block_hash: "000000000000015d6077a411a8f5cc95caf775ccf11c54e27df75ce58d187313",
        note: "Duplicate pushdata 913bcc2be49cb534c20474c4dee1e9c4c317e7eb",
        filter: "09027acea61b6cc3fb33f5d52f7d088a6b2f75d234e89ca800",
        elements: &[
            "52534b424c4f434b3acd16772ad61a3c5f00287480b720f6035d5e54c9efc71be94bb5e3727f109090",
            "76a9143ebc40e411ed3c76f86711507ab952300890397288ac",
            "76a91450333046115eaa0ac9e0216565f945070e44573988ac",
            "76a914876fbb82ec05caa6af7a3b5e5a983aae6c6cc6d688ac",
            "76a914913bcc2be49cb534c20474c4dee1e9c4c317e7eb88ac",
            "76a914c01a7ca16b47be50cbdbc60724f701d52d75156688ac",
            "a9148fc37ad460fdfbd2b44fe446f6e3071a4f64faa687",
            "a914b7e6f7ff8658b2d1fb107e3d7be7af4742e6b1b387",
            "a914feb8a29635c56d9cd913122f90678756bf23887687",
        ],
    },
    CoreVector {
        height: 987_876,
        block_hash: "0000000000000c00901f2049055e2a437c819d79a3d54fd63e6af796cd7b8a79",
        note: "Coinbase tx has unparseable output script",
        filter: "010c0b40",
        elements: &["76a914c486de584a735ec2f22da7cd9681614681f92173d83d0aa68688ac"],
    },
    CoreVector {
        height: 1_263_442,
        block_hash: "000000006f27ddfe1dd680044a34548f41bed47eba9e6f0b310da21423bc5f33",
        note: "Includes witness data",
        filter: "0385acb4f0fe889ef0",
        elements: &[
            "001446c29eabe8208a33aa1023c741fa79aa92e881ff",
            "002027a5000c7917f785d8fc6e5a55adfca8717ecb973ebb7743849ff956d896a7ed",
            "76a914f2c25ac3d59f3d674b1d1d0a25c27339aaac0ba688ac",
        ],
    },
    CoreVector {
        height: 1_414_221,
        block_hash: "0000000000000027b2b3b3381f114f674f481544ff2be37ae3788d7e078383b1",
        note: "Empty data",
        filter: "00",
        elements: &[],
    },
];
