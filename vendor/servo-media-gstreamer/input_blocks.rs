// Keep appsrc's original 4 KiB granularity and absolute byte offsets.
use bytes::Bytes;

const BLOCK: usize = 4096;
const SHARE_LIMIT: usize = 16 * BLOCK;

pub(super) fn split(data: Vec<u8>) -> impl ExactSizeIterator<Item = (usize, Bytes)> {
    // GstBuffer owns each slice independently. Limit backing capacity so a
    // small tail or a downstream seek cannot pin an entire large response.
    let share = data.capacity() <= SHARE_LIMIT && data.capacity() <= data.len().max(BLOCK) * 2;
    let data = Bytes::from(data);
    (0..data.len().div_ceil(BLOCK)).map(move |index| {
        let start = index * BLOCK;
        let end = (start + BLOCK).min(data.len());
        let block = if share {
            data.slice(start..end)
        } else {
            Bytes::copy_from_slice(&data[start..end])
        };
        (start, block)
    })
}
