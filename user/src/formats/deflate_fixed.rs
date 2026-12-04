//! Single fixed-Huffman DEFLATE block (RFC 1951 §3.2.6), without allocation.
//! One previous position per three-byte hash keeps match searches bounded.
struct Bits<'a> {
    output: &'a mut [u8],
    bit: usize,
}

impl Bits<'_> {
    fn put(&mut self, value: usize, width: usize) -> Option<()> {
        for shift in 0..width {
            let byte = self.output.get_mut(self.bit / 8)?;
            let offset = self.bit % 8;
            if offset == 0 {
                *byte = 0;
            }
            *byte |= (((value >> shift) & 1) as u8) << offset;
            self.bit += 1;
        }
        Some(())
    }

    fn code(&mut self, value: u16, width: usize) -> Option<()> {
        self.put((value.reverse_bits() >> (16 - width)) as usize, width)
    }

    fn symbol(&mut self, symbol: u16) -> Option<()> {
        match symbol {
            0..=143 => self.code(symbol + 48, 8),
            144..=255 => self.code(symbol - 144 + 400, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(symbol - 280 + 192, 8),
        }
    }

    fn reference(&mut self, len: usize, distance: usize) -> Option<()> {
        const LENGTHS: [usize; 29] = [
            3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99,
            115, 131, 163, 195, 227, 258,
        ];
        let code = LENGTHS.partition_point(|&base| base <= len) - 1;
        self.symbol(257 + code as u16)?;
        let extra = if code == 28 {
            0
        } else {
            (code / 4).saturating_sub(1)
        };
        self.put(len - LENGTHS[code], extra)?;

        let value = distance - 1;
        let extra = if value < 4 {
            0
        } else {
            value.ilog2() as usize - 1
        };
        let code = if value < 4 {
            value
        } else {
            2 * (extra + 1) + ((value >> extra) & 1)
        };
        self.code(code as u16, 5)?;
        self.put(value, extra)
    }
}

pub fn compress(input: &[u8], output: &mut [u8]) -> Option<usize> {
    compress_block(input, output, true)
}

/// Non-final bands end with an empty stored block to align the next header to a byte.
pub fn compress_block(input: &[u8], output: &mut [u8], last: bool) -> Option<usize> {
    let mut bits = Bits { output, bit: 0 };
    bits.put(2 | usize::from(last), 3)?; // BFINAL, BTYPE=01
    let mut history = [u32::MAX; 1024];
    let mut at = 0;
    while at < input.len() {
        if let Some(&[a, b, c]) = input[at..].first_chunk::<3>() {
            let hash =
                (usize::from(a) * 251 + usize::from(b) * 31 + usize::from(c)) % history.len();
            let prior = core::mem::replace(&mut history[hash], at as u32) as usize;
            if prior < at && at - prior <= 32768 {
                let limit = (input.len() - at).min(258);
                let mut length = 0;
                while length < limit && input[prior + length] == input[at + length] {
                    length += 1;
                }
                if length >= 3 {
                    bits.reference(length, at - prior)?;
                    at += length;
                    continue;
                }
            }
        }
        bits.symbol(u16::from(input[at]))?;
        at += 1;
    }
    bits.symbol(256)?;
    if !last {
        bits.put(0, 3)?; // BFINAL=0; BTYPE=00
        bits.put(0, (8 - bits.bit % 8) % 8)?;
        bits.put(0, 16)?;
        bits.put(0xffff, 16)?;
    }
    Some(bits.bit.div_ceil(8))
}
