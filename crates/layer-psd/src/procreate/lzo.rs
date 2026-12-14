// Adapted from ProCraft `crates/engine/src/lzo.rs` (commit 59a8a29a4f91).
// Copyright (c) 2026 ArtCraft Team and the ProCraft contributors. MIT OR Apache-2.0.
// See THIRD_PARTY_NOTICES.md.

pub fn decode(data: &[u8], len: usize) -> Option<Vec<u8>> {
    let mut s = Stream { data, at: 0, out: Vec::new(), len };
    s.out.try_reserve_exact(len).ok()?;
    let mut state;
    let first = *data.first()?;
    if first > 17 {
        s.at = 1;
        let n = usize::from(first - 17);
        s.literals(n)?;
        state = n.min(4);
    } else {
        state = 0;
    }
    loop {
        let t = usize::from(s.byte()?);
        let trailing = if t < 16 {
            match state {
                0 => {
                    let n = if t == 0 { s.long(15)? } else { t };
                    s.literals(n + 3)?;
                    state = 4;
                    continue;
                }
                1..=3 => {
                    let back = (usize::from(s.byte()?) << 2) + (t >> 2) + 1;
                    s.copy(back, 2)?;
                    t & 3
                }
                _ => {
                    let back = (usize::from(s.byte()?) << 2) + (t >> 2) + 2049;
                    s.copy(back, 3)?;
                    t & 3
                }
            }
        } else if t < 32 {
            let n = if t & 7 == 0 { s.long(7)? } else { t & 7 };
            let v = s.le16()?;
            let back = 16384 + ((t & 8) << 11) + (v >> 2);
            if back == 16384 {
                break;
            }
            s.copy(back, n + 2)?;
            v & 3
        } else if t < 64 {
            let n = if t & 31 == 0 { s.long(31)? } else { t & 31 };
            let v = s.le16()?;
            s.copy((v >> 2) + 1, n + 2)?;
            v & 3
        } else {
            let n = if t < 128 { 3 + ((t >> 5) & 1) } else { 5 + ((t >> 5) & 3) };
            let back = (usize::from(s.byte()?) << 3) + ((t >> 2) & 7) + 1;
            s.copy(back, n)?;
            t & 3
        };
        s.literals(trailing)?;
        state = trailing;
    }
    (s.out.len() == len).then_some(s.out)
}

struct Stream<'a> {
    data: &'a [u8],
    at: usize,
    out: Vec<u8>,
    len: usize,
}

impl Stream<'_> {
    fn byte(&mut self) -> Option<u8> {
        let b = *self.data.get(self.at)?;
        self.at += 1;
        Some(b)
    }

    fn le16(&mut self) -> Option<usize> {
        Some(usize::from(self.byte()?) | usize::from(self.byte()?) << 8)
    }

    fn long(&mut self, base: usize) -> Option<usize> {
        let mut n = base;
        loop {
            match self.byte()? {
                0 => n = n.checked_add(255)?,
                b => return n.checked_add(usize::from(b)),
            }
        }
    }

    fn literals(&mut self, n: usize) -> Option<()> {
        if self.out.len().checked_add(n)? > self.len {
            return None;
        }
        let run = self.data.get(self.at..self.at.checked_add(n)?)?;
        self.out.extend_from_slice(run);
        self.at += n;
        Some(())
    }

    fn copy(&mut self, back: usize, n: usize) -> Option<()> {
        if self.out.len().checked_add(n)? > self.len {
            return None;
        }
        let from = self.out.len().checked_sub(back)?;
        for k in from..from + n {
            let b = *self.out.get(k)?;
            self.out.push(b);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::decode;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn lzo_streams_with_literal_runs_and_copies_decode_exactly() {
        let text = b"hello hello hello world".repeat(3);
        let packed = hex("0368656c6c6f202a140002776f726c642a4000ac012a58000d656c6c6f2068656c6c6f20776f726c64110000");
        assert_eq!(decode(&packed, text.len()), Some(text.clone()));
        let tighter = hex("1768656c6c6f202a140002776f726c64200d5800110000");
        assert_eq!(decode(&tighter, text.len()), Some(text.clone()));
        assert_eq!(decode(&packed, text.len() + 1), None);
        assert_eq!(decode(&packed[..packed.len() - 3], text.len()), None);
        assert_eq!(decode(&[0x01, 0x61, 0x62, 0x63, 0x64, 0x80, 0xff, 0x11, 0, 0], 12), None);
    }
}
