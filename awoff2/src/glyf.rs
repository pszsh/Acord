use crate::Error;

const ARG_1_AND_2_ARE_WORDS: u16 = 0x0001;
const WE_HAVE_A_SCALE: u16 = 0x0008;
const MORE_COMPONENTS: u16 = 0x0020;
const WE_HAVE_AN_X_AND_Y_SCALE: u16 = 0x0040;
const WE_HAVE_A_TWO_BY_TWO: u16 = 0x0080;
const WE_HAVE_INSTRUCTIONS: u16 = 0x0100;

const WORD_CODE: u8 = 253;
const ONE_MORE_BYTE_CODE2: u8 = 254;
const ONE_MORE_BYTE_CODE1: u8 = 255;
const LOWEST_U_CODE: u16 = 253;

pub(crate) struct Reconstructed {
    pub glyf: Vec<u8>,
    pub loca: Vec<u8>,
}

struct Stream<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Stream<'a> {
    fn new(data: &'a [u8]) -> Self {
        Stream { data, at: 0 }
    }

    fn u8(&mut self) -> Result<u8, Error> {
        let b = *self.data.get(self.at).ok_or(Error::BadGlyfStream)?;
        self.at += 1;
        Ok(b)
    }

    fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }

    fn i16(&mut self) -> Result<i16, Error> {
        Ok(self.u16()? as i16)
    }

    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_be_bytes([self.u8()?, self.u8()?, self.u8()?, self.u8()?]))
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.at.checked_add(n).ok_or(Error::BadGlyfStream)?;
        let slice = self.data.get(self.at..end).ok_or(Error::BadGlyfStream)?;
        self.at = end;
        Ok(slice)
    }

    fn u255(&mut self) -> Result<u16, Error> {
        let code = self.u8()?;
        match code {
            WORD_CODE => self.u16(),
            ONE_MORE_BYTE_CODE1 => Ok(u16::from(self.u8()?) + LOWEST_U_CODE),
            ONE_MORE_BYTE_CODE2 => Ok(u16::from(self.u8()?) + LOWEST_U_CODE + 255),
            other => Ok(u16::from(other)),
        }
    }
}

fn with_sign(flag: u8, base: i32) -> i32 {
    if flag & 1 != 0 { base } else { -base }
}

fn triplet(flag: u8, stream: &mut Stream) -> Result<(i32, i32), Error> {
    let on = flag & 0x7f;
    if on < 10 {
        let b = i32::from(stream.u8()?);
        Ok((0, with_sign(on, ((i32::from(on) & 14) << 7) + b)))
    } else if on < 20 {
        let b = i32::from(stream.u8()?);
        Ok((with_sign(on, (((i32::from(on) - 10) & 14) << 7) + b), 0))
    } else if on < 84 {
        let b0 = i32::from(on) - 20;
        let b1 = i32::from(stream.u8()?);
        Ok((
            with_sign(on, 1 + (b0 & 0x30) + (b1 >> 4)),
            with_sign(on >> 1, 1 + ((b0 & 0x0c) << 2) + (b1 & 0x0f)),
        ))
    } else if on < 120 {
        let b0 = i32::from(on) - 84;
        let b1 = i32::from(stream.u8()?);
        let b2 = i32::from(stream.u8()?);
        Ok((
            with_sign(on, 1 + ((b0 / 12) << 8) + b1),
            with_sign(on >> 1, 1 + (((b0 % 12) >> 2) << 8) + b2),
        ))
    } else if on < 124 {
        let b1 = i32::from(stream.u8()?);
        let b2 = i32::from(stream.u8()?);
        let b3 = i32::from(stream.u8()?);
        Ok((with_sign(on, (b1 << 4) + (b2 >> 4)), with_sign(on >> 1, ((b2 & 0x0f) << 8) + b3)))
    } else {
        let b1 = i32::from(stream.u8()?);
        let b2 = i32::from(stream.u8()?);
        let b3 = i32::from(stream.u8()?);
        let b4 = i32::from(stream.u8()?);
        Ok((with_sign(on, (b1 << 8) + b2), with_sign(on >> 1, (b3 << 8) + b4)))
    }
}

fn push_i16(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&(v.clamp(-32768, 32767) as i16).to_be_bytes());
}

pub(crate) fn reconstruct(data: &[u8]) -> Result<Reconstructed, Error> {
    let mut head = Stream::new(data);
    let _reserved = head.u16()?;
    let option_flags = head.u16()?;
    let num_glyphs = head.u16()? as usize;
    let _index_format = head.u16()?;

    let n_contour_size = head.u32()? as usize;
    let n_points_size = head.u32()? as usize;
    let flag_size = head.u32()? as usize;
    let glyph_size = head.u32()? as usize;
    let composite_size = head.u32()? as usize;
    let bbox_size = head.u32()? as usize;
    let instruction_size = head.u32()? as usize;
    if option_flags & 1 != 0 {
        let _overlap_size = head.u32()?;
    }

    let mut cursor = head.at;
    let mut slice = |len: usize| -> Result<&[u8], Error> {
        let end = cursor.checked_add(len).ok_or(Error::BadGlyfStream)?;
        let s = data.get(cursor..end).ok_or(Error::BadGlyfStream)?;
        cursor = end;
        Ok(s)
    };

    let n_contour_bytes = slice(n_contour_size)?.to_vec();
    let n_points_bytes = slice(n_points_size)?.to_vec();
    let flag_bytes = slice(flag_size)?.to_vec();
    let glyph_bytes = slice(glyph_size)?.to_vec();
    let composite_bytes = slice(composite_size)?.to_vec();
    let bbox_bytes = slice(bbox_size)?.to_vec();
    let instruction_bytes = slice(instruction_size)?.to_vec();

    let bitmap_len = 4 * num_glyphs.div_ceil(32);
    if bbox_bytes.len() < bitmap_len {
        return Err(Error::BadGlyfStream);
    }
    let bbox_bitmap = bbox_bytes[..bitmap_len].to_vec();
    let mut bbox_values = Stream::new(&bbox_bytes[bitmap_len..]);

    let mut n_contours = Stream::new(&n_contour_bytes);
    let mut n_points = Stream::new(&n_points_bytes);
    let mut glyphs = Stream::new(&glyph_bytes);
    let mut composites = Stream::new(&composite_bytes);
    let mut instructions = Stream::new(&instruction_bytes);
    let mut flags_at = 0usize;

    let has_bbox = |glyph: usize| -> bool {
        bbox_bitmap
            .get(glyph / 8)
            .is_some_and(|byte| byte & (0x80 >> (glyph % 8)) != 0)
    };

    let mut glyf: Vec<u8> = Vec::new();
    let mut offsets: Vec<u32> = Vec::with_capacity(num_glyphs + 1);
    offsets.push(0);

    for glyph in 0..num_glyphs {
        let contours = n_contours.i16()?;
        let start = glyf.len();

        if contours == 0 {
            offsets.push(glyf.len() as u32);
            continue;
        }

        if contours < 0 {
            let composite_start = composites.at;
            let mut have_instructions = false;
            loop {
                let flags = composites.u16()?;
                let _glyph_index = composites.u16()?;
                have_instructions |= flags & WE_HAVE_INSTRUCTIONS != 0;
                let args = if flags & ARG_1_AND_2_ARE_WORDS != 0 { 4 } else { 2 };
                composites.take(args)?;
                if flags & WE_HAVE_A_TWO_BY_TWO != 0 {
                    composites.take(8)?;
                } else if flags & WE_HAVE_AN_X_AND_Y_SCALE != 0 {
                    composites.take(4)?;
                } else if flags & WE_HAVE_A_SCALE != 0 {
                    composites.take(2)?;
                }
                if flags & MORE_COMPONENTS == 0 {
                    break;
                }
            }
            let body = composite_bytes
                .get(composite_start..composites.at)
                .ok_or(Error::BadGlyfStream)?
                .to_vec();

            if !has_bbox(glyph) {
                return Err(Error::BadGlyfStream);
            }
            glyf.extend_from_slice(&(-1i16).to_be_bytes());
            glyf.extend_from_slice(bbox_values.take(8)?);
            glyf.extend_from_slice(&body);

            if have_instructions {
                let len = glyphs.u255()? as usize;
                glyf.extend_from_slice(&(len as u16).to_be_bytes());
                glyf.extend_from_slice(instructions.take(len)?);
            }
            pad_to_four(&mut glyf, start);
            offsets.push(glyf.len() as u32);
            continue;
        }

        let contours = contours as usize;
        let mut ends: Vec<u16> = Vec::with_capacity(contours);
        let mut total = 0usize;
        for _ in 0..contours {
            let count = n_points.u255()? as usize;
            total += count;
            ends.push((total.saturating_sub(1)) as u16);
        }

        let flags = flag_bytes.get(flags_at..flags_at + total).ok_or(Error::BadGlyfStream)?;
        flags_at += total;

        let mut xs: Vec<i32> = Vec::with_capacity(total);
        let mut ys: Vec<i32> = Vec::with_capacity(total);
        let (mut x, mut y) = (0i32, 0i32);
        for flag in flags {
            let (dx, dy) = triplet(*flag, &mut glyphs)?;
            x += dx;
            y += dy;
            xs.push(x);
            ys.push(y);
        }

        let instruction_len = glyphs.u255()? as usize;
        let instruction_data = instructions.take(instruction_len)?;

        glyf.extend_from_slice(&(contours as i16).to_be_bytes());
        if has_bbox(glyph) {
            glyf.extend_from_slice(bbox_values.take(8)?);
        } else {
            push_i16(&mut glyf, *xs.iter().min().unwrap_or(&0));
            push_i16(&mut glyf, *ys.iter().min().unwrap_or(&0));
            push_i16(&mut glyf, *xs.iter().max().unwrap_or(&0));
            push_i16(&mut glyf, *ys.iter().max().unwrap_or(&0));
        }
        for end in &ends {
            glyf.extend_from_slice(&end.to_be_bytes());
        }
        glyf.extend_from_slice(&(instruction_len as u16).to_be_bytes());
        glyf.extend_from_slice(instruction_data);

        for flag in flags {
            glyf.push(if flag >> 7 == 0 { 0x01 } else { 0x00 });
        }
        let mut prev = 0i32;
        for value in &xs {
            push_i16(&mut glyf, value - prev);
            prev = *value;
        }
        let mut prev = 0i32;
        for value in &ys {
            push_i16(&mut glyf, value - prev);
            prev = *value;
        }

        pad_to_four(&mut glyf, start);
        offsets.push(glyf.len() as u32);
    }

    let mut loca = Vec::with_capacity(offsets.len() * 4);
    for offset in &offsets {
        loca.extend_from_slice(&offset.to_be_bytes());
    }

    Ok(Reconstructed { glyf, loca })
}

fn pad_to_four(out: &mut Vec<u8>, start: usize) {
    while !(out.len() - start).is_multiple_of(4) {
        out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn u255_reads_each_escape_form() {
        assert_eq!(Stream::new(&[7]).u255().unwrap(), 7);
        assert_eq!(Stream::new(&[WORD_CODE, 0x12, 0x34]).u255().unwrap(), 0x1234);
        assert_eq!(Stream::new(&[ONE_MORE_BYTE_CODE1, 10]).u255().unwrap(), 263);
        assert_eq!(Stream::new(&[ONE_MORE_BYTE_CODE2, 10]).u255().unwrap(), 518);
    }

    #[test]
    fn sign_follows_the_low_flag_bit() {
        assert_eq!(with_sign(1, 40), 40);
        assert_eq!(with_sign(0, 40), -40);
    }

    #[test]
    fn a_short_triplet_moves_only_in_y() {
        let mut s = Stream::new(&[5]);
        let (dx, dy) = triplet(1, &mut s).unwrap();
        assert_eq!(dx, 0);
        assert_eq!(dy, 5);
    }

    #[test]
    fn a_truncated_stream_is_an_error_not_a_panic() {
        assert!(reconstruct(&[0, 0, 0]).is_err());
    }

    fn one_composite_then_empties(num_glyphs: u16) -> Vec<u8> {
        let mut contours = vec![0xFF, 0xFF];
        contours.resize(2 * num_glyphs as usize, 0);
        let composite = [0x00, 0x03, 0x00, 0x01, 0x00, 0x0A, 0x00, 0x14];
        let mut bbox = vec![0u8; 4 * (num_glyphs as usize).div_ceil(32)];
        bbox[0] = 0x80;
        bbox.extend_from_slice(&[0x00, 0x01, 0x00, 0x02, 0x00, 0x03, 0x00, 0x04]);

        let mut stream = vec![0, 0, 0, 0];
        stream.extend_from_slice(&num_glyphs.to_be_bytes());
        stream.extend_from_slice(&[0, 1]);
        for size in [contours.len(), 0, 0, 0, composite.len(), bbox.len(), 0] {
            stream.extend_from_slice(&(size as u32).to_be_bytes());
        }
        stream.extend_from_slice(&contours);
        stream.extend_from_slice(&composite);
        stream.extend_from_slice(&bbox);
        stream
    }

    #[test]
    fn a_stored_bounding_box_is_read_after_a_bitmap_padded_to_whole_32_bit_words() {
        let header_of_glyph_zero = |num_glyphs: u16| {
            let rebuilt = reconstruct(&one_composite_then_empties(num_glyphs)).expect("a well formed stream rebuilds");
            rebuilt.glyf[..10].to_vec()
        };
        let composite_with_box = vec![0xFF, 0xFF, 0x00, 0x01, 0x00, 0x02, 0x00, 0x03, 0x00, 0x04];
        assert_eq!(
            [header_of_glyph_zero(3), header_of_glyph_zero(32)],
            [composite_with_box.clone(), composite_with_box],
            "3 glyphs need 1 byte of bitmap and 3 of padding, 32 need 4 and none; read from 1 byte in, the box \\
             of a composite or of any glyph whose box is stored is garbage and draws it far from its place"
        );
    }
}
