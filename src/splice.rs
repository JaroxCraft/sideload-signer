//! Changing the start and end of compressed data without compressing the middle again.
//!
//! Deflate data is a row of blocks. Signing changes only the first few kilobytes of a program and its
//! end, so the blocks in between are taken over as they are. A block may refer to the 32 KB before
//! it, which is why the first reused block starts at least that far behind the last change.
//!
//! Blocks can start in the middle of a byte. Instead of shifting every bit, small empty blocks are put
//! in front until the reused ones land on the same bit position they had before.

use std::io;

use libz_rs_sys as zlib;

/// How far back a block may refer.
pub const WINDOW: usize = 32 * 1024;

/// A place between two blocks: how much was unpacked up to there, and its position in bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Boundary {
    pub unpacked: u64,
    pub bit: u64,
}

/// Unpacks raw deflate data and stops at every block boundary.
pub struct BlockReader<'a> {
    stream: Box<zlib::z_stream>,
    raw: &'a [u8],
    consumed: usize,
    pub unpacked: u64,
    pub finished: bool,
}

impl<'a> BlockReader<'a> {
    pub fn new(raw: &'a [u8]) -> io::Result<BlockReader<'a>> {
        let mut stream = Box::<zlib::z_stream>::default();
        let size = std::mem::size_of::<zlib::z_stream>() as i32;
        // SAFETY: the stream is a valid, empty z_stream that stays at one address in its box.
        // Negative window bits mean raw deflate data.
        let result = unsafe { zlib::inflateInit2_(&mut *stream, -15, zlib::zlibVersion(), size) };
        if result != zlib::Z_OK {
            return Err(io::Error::other("cannot start unpacking"));
        }
        Ok(BlockReader { stream, raw, consumed: 0, unpacked: 0, finished: false })
    }

    /// Unpack some data into `buffer`. Returns how much, and the boundary if it ended at one that has
    /// another block behind it.
    pub fn read(&mut self, buffer: &mut [u8]) -> io::Result<(usize, Option<Boundary>)> {
        let input = &self.raw[self.consumed..];
        let input = &input[..input.len().min(1 << 30)];
        self.stream.next_in = input.as_ptr();
        self.stream.avail_in = input.len() as u32;
        self.stream.next_out = buffer.as_mut_ptr();
        self.stream.avail_out = buffer.len().min(1 << 30) as u32;
        let room = self.stream.avail_out;
        // SAFETY: input and output pointers and lengths were just set from live slices.
        let result = unsafe { zlib::inflate(&mut *self.stream, zlib::Z_BLOCK) };
        let used = input.len() - self.stream.avail_in as usize;
        let produced = (room - self.stream.avail_out) as usize;
        self.consumed += used;
        self.unpacked += produced as u64;
        let state = self.stream.data_type;
        let at_boundary = state & 128 != 0;
        match result {
            zlib::Z_STREAM_END => self.finished = true,
            zlib::Z_OK => {}
            zlib::Z_BUF_ERROR if at_boundary || produced > 0 || used > 0 => {}
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "damaged compressed data")),
        }
        let more_blocks = at_boundary && state & 64 == 0 && !self.finished;
        let unused_bits = (state & 7) as u64;
        let boundary =
            more_blocks.then(|| Boundary { unpacked: self.unpacked, bit: self.consumed as u64 * 8 - unused_bits });
        Ok((produced, boundary))
    }
}

impl Drop for BlockReader<'_> {
    fn drop(&mut self) {
        // SAFETY: the stream was set up by `new` and is not used again.
        unsafe { zlib::inflateEnd(&mut *self.stream) };
    }
}

/// Collects bits in the order deflate stores them: the lowest bit of a byte comes first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u32,
}

impl Bits {
    fn push(&mut self, value: u32, count: u32) {
        for index in 0..count {
            if self.used == 0 {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().unwrap() |= ((value >> index & 1) as u8) << self.used;
            self.used = (self.used + 1) % 8;
        }
    }

    /// Prefix codes are stored starting with their highest bit.
    fn push_code(&mut self, code: u32, length: u32) {
        (0..length).rev().for_each(|bit| self.push(code >> bit, 1));
    }

    /// An empty block with fixed codes: 10 bits.
    fn empty_fixed_block(&mut self) {
        self.push(0b010, 3);
        self.push(0, 7);
    }

    /// An empty block that describes its own codes: 97 bits, the only kind with an odd length.
    fn empty_dynamic_block(&mut self) {
        self.push(0b100, 3);
        self.push(0, 5); // 257 literal and length codes
        self.push(0, 5); // 1 distance code
        self.push(15, 4); // 19 code length codes, in the order below
        // Lengths of the codes for the run-length alphabet: 18 (a run of zeros) gets 1 bit, 0 and 1 get 2.
        const ORDER: [u8; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
        for symbol in ORDER {
            self.push(
                match symbol {
                    18 => 1,
                    0 | 1 => 2,
                    _ => 0,
                },
                3,
            );
        }
        const ZEROS: (u32, u32) = (0b0, 1);
        const ZERO: (u32, u32) = (0b10, 2);
        const ONE: (u32, u32) = (0b11, 2);
        self.push_code(ONE.0, ONE.1); // symbol 0 has a 1-bit code
        for run in [138, 117] {
            self.push_code(ZEROS.0, ZEROS.1); // symbols 1 to 255 are not used
            self.push(run - 11, 7);
        }
        self.push_code(ONE.0, ONE.1); // symbol 256, the end of the block, has a 1-bit code
        self.push_code(ZERO.0, ZERO.1); // no distances
        self.push_code(1, 1); // the end of the block
    }
}

/// The compressed data between two boundaries, made to follow byte-aligned data and to be followed by
/// byte-aligned data. Returns what goes in front, the untouched bytes, and what goes behind.
pub fn reuse(raw: &[u8], from: Boundary, to: Boundary) -> (Vec<u8>, &[u8], Vec<u8>) {
    if from.bit == to.bit {
        return (Vec::new(), &[], Vec::new());
    }
    let phase = (from.bit % 8) as u32;
    let mut front = Bits::default();
    if phase % 2 == 1 {
        front.empty_dynamic_block();
    }
    (0..phase / 2).for_each(|_| front.empty_fixed_block());
    debug_assert_eq!(front.used, phase);

    let (first, last) = ((from.bit / 8) as usize, (to.bit / 8) as usize);
    let (start_bits, end_bits) = (0xffu8 << phase, !(0xffu8.checked_shl((to.bit % 8) as u32).unwrap_or(0)));
    let mut behind = Bits::default();
    let mut middle: &[u8] = &[];
    if first == last {
        // Everything reused lies within a single byte, which then starts what goes behind.
        let started = if phase == 0 { 0 } else { front.bytes.pop().unwrap() };
        behind.bytes.push(started | raw[first] & start_bits & end_bits);
        behind.used = (to.bit % 8) as u32;
    } else {
        let mut whole_from = first;
        if phase != 0 {
            *front.bytes.last_mut().unwrap() |= raw[first] & start_bits;
            whole_from += 1;
        }
        middle = &raw[whole_from..last];
        if !to.bit.is_multiple_of(8) {
            behind.bytes.push(raw[last] & end_bits);
            behind.used = (to.bit % 8) as u32;
        }
    }
    // An empty stored block ends on a byte boundary.
    behind.push(0, 3);
    behind.bytes.extend([0, 0, 0xff, 0xff]);
    (front.bytes, middle, behind.bytes)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    /// Text, noise and repetition, so that all kinds of blocks occur.
    fn sample(length: usize) -> Vec<u8> {
        let mut state = 12345u32;
        let mut data = Vec::with_capacity(length);
        while data.len() < length {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            match state >> 29 {
                0 | 1 => {
                    (0..state >> 20 & 0xfff).for_each(|index| data.push((state >> (index % 24)) as u8 ^ index as u8))
                }
                2 => data.extend(vec![0; (state >> 16 & 0x3fff) as usize]),
                _ => data.extend(format!("symbol_{} {:x} ", state % 977, state).bytes()),
            }
        }
        data.truncate(length);
        data
    }

    #[test]
    fn reused_blocks_unpack_to_the_same_data() {
        let data = sample(900_000);
        let mut phases = std::collections::BTreeSet::new();
        for level in [3, 5, 6, 9] {
            let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(level));
            encoder.write_all(&data).unwrap();
            let raw = encoder.finish().unwrap();
            let mut reader = BlockReader::new(&raw).unwrap();
            let (mut buffer, mut boundaries, mut unpacked) = (vec![0; 50_000], Vec::new(), Vec::new());
            while !reader.finished {
                let (count, boundary) = reader.read(&mut buffer).unwrap();
                unpacked.extend_from_slice(&buffer[..count]);
                boundaries.extend(boundary.filter(|boundary| boundary.unpacked >= WINDOW as u64));
            }
            assert_eq!(unpacked, data);
            assert!(boundaries.len() > 5);
            let last = *boundaries.last().unwrap();
            let far = boundaries.iter().map(|&from| (from, last));
            let near = boundaries.windows(2).map(|pair| (pair[0], pair[1]));
            for (from, to) in far.chain(near) {
                phases.insert(from.bit % 8);
                let stored = |piece: &[u8]| crate::archive::deflate_piece(piece, 6, false);
                let (front, middle, behind) = reuse(&raw, from, to);
                let end = crate::archive::deflate_piece(&data[to.unpacked as usize..], 6, true);
                let joined = [&stored(&data[..from.unpacked as usize])[..], &front, middle, &behind, &end].concat();
                let mut result = Vec::new();
                flate2::read::DeflateDecoder::new(&joined[..]).read_to_end(&mut result).unwrap();
                assert!(result == data, "level {level}, from {from:?}");
            }
        }
        assert_eq!(phases.len(), 8, "every bit position must be covered: {phases:?}");
    }
}
