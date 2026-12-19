#![no_main]

use libfuzzer_sys::fuzz_target;
use nxc_codec::{decode_with_id, inverse_transform_with_id};
use nxc_core::{CodecId, TransformId};

fuzz_target!(|data: &[u8]| {
    if data.len() < 4 {
        return;
    }
    let Ok(codec_id) = CodecId::try_from(data[0]) else {
        return;
    };
    let Ok(transform_id) = TransformId::try_from(data[1]) else {
        return;
    };
    let expected_len = (data[2] as usize) | ((data[3] as usize) << 8);
    let expected_len = expected_len.min(16 * 1024);

    let mut decoded = Vec::new();
    if decode_with_id(codec_id, &data[4..], &[], expected_len, &mut decoded).is_ok() {
        let mut out = Vec::new();
        let _ = inverse_transform_with_id(transform_id, &decoded, &[4], &mut out);
    }
});
