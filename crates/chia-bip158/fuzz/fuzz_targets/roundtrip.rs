#![no_main]
use libfuzzer_sys::fuzz_target;

use chia_bip158::Bip158Filter;

fuzz_target!(|data: &[u8]| {
    let mut elements: Vec<&[u8]> = Vec::new();
    let mut rest = data;

    while let Some((&length, tail)) = rest.split_first() {
        let size = usize::from(length) % (tail.len() + 1);
        let (element, next) = tail.split_at(size);
        elements.push(element);
        rest = next;
    }

    let Ok(filter) = Bip158Filter::new(elements.iter().copied()) else {
        return;
    };
    let Ok(decoded) = Bip158Filter::from_encoded(filter.encoded()) else {
        panic!("constructed filter failed to decode");
    };

    assert_eq!(decoded.encoded(), filter.encoded());
    assert_eq!(decoded.n(), filter.n());

    for element in elements {
        assert!(decoded.matches(element));
    }
});
