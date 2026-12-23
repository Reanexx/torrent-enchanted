//! Torrent Enchanted addition: broken input from strangers must be refused, never crash.
//! Run with CARGO_PROFILE_TEST_OVERFLOW_CHECKS=false, as in the released app: `atoi` overflows
//! on absurd numbers, and the length check after it refuses them.

use peer_binary_protocol::{Handshake, Message};
use rand::{RngExt, SeedableRng, rngs::SmallRng};

use crate::torrent_from_bytes;

fn mutate(rng: &mut SmallRng, sample: &[u8]) -> Vec<u8> {
    let mut b = sample.to_vec();
    for _ in 0..rng.random_range(1..6) {
        if b.is_empty() {
            break;
        }
        let i = rng.random_range(0..b.len());
        match rng.random_range(0..5) {
            0 => b[i] = rng.random(),
            1 => b[i] = *b"0129-:deil\0\xff".get(rng.random_range(0..12)).unwrap(),
            2 => b.truncate(i),
            3 => b.insert(i, b'9'),
            _ => drop(b.remove(i)),
        }
    }
    b
}

#[test]
fn garbage_is_refused() {
    let mut rng = SmallRng::seed_from_u64(7);
    let torrent = b"d8:announce10:http://a/b4:infod5:filesld6:lengthi9e4:pathl1:a1:beed4:attr1:p6:lengthi7e4:pathl1:ceee4:name1:n12:piece lengthi16384e6:pieces20:hhhhhhhhhhhhhhhhhhhhee";
    assert!(torrent_from_bytes(torrent).unwrap().info.data.validate().is_ok());
    for _ in 0..300_000 {
        let b = mutate(&mut rng, torrent);
        if let Ok(t) = torrent_from_bytes(&b)
            && let Ok(v) = t.info.data.validate()
        {
            for f in v.iter_file_details_ext() {
                let path = f.details.filename.to_pathbuf();
                assert!(path.components().all(|c| matches!(c, std::path::Component::Normal(_))), "{path:?}");
            }
        }
    }
    let messages: [&[u8]; 6] = [
        b"\0\0\0\x05\x04\0\0\0\x01",
        b"\0\0\0\x0d\x06\0\0\0\x01\0\0\0\0\0\0\x40\0",
        b"\0\0\0\x0b\x07\0\0\0\x01\0\0\0\0ab",
        b"\0\0\0\x03\x05\xff\xf0",
        b"\0\0\0\x36\x14\0d1:md11:ut_metadatai1e6:ut_pexi2ee13:metadata_sizei99ee",
        b"\0\0\0\x2a\x14\x01d8:msg_typei1e5:piecei0e10:total_sizei4eeabcd",
    ];
    for i in 0..600_000 {
        let b = mutate(&mut rng, messages[i % messages.len()]);
        // The buffer is a ring: a message may be in two parts.
        let (x, y) = b.split_at(rng.random_range(0..=b.len()));
        let _ = Message::deserialize(x, y);
        let _ = Handshake::deserialize(&b);
    }
}
