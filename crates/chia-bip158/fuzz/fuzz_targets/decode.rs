#![no_main]
use libfuzzer_sys::fuzz_target;

use chia_bip158::Bip158Filter;

fuzz_target!(|data: &[u8]| {
    if let Ok(filter) = Bip158Filter::from_encoded(data) {
        assert_eq!(filter.encoded(), data);
        let _ = filter.matches(data);
        let _ = filter.match_any([data, &data[..data.len() / 2]]);
    }
});
