//! Minimal JPEG Lossless (Process 14, Selection Value 1) decoder.
//!
//! Handles the single-component streams found in DICOM encapsulated pixel
//! data with transfer syntax 1.2.840.10008.1.2.4.70.

use crate::dicom::LoadError;

const MARKER_SOI: u8 = 0xD8;
const MARKER_EOI: u8 = 0xD9;
const MARKER_SOF3: u8 = 0xC3;
const MARKER_DHT: u8 = 0xC4;
const MARKER_SOS: u8 = 0xDA;
const MARKER_DRI: u8 = 0xDD;

struct HuffmanTable {
    counts: [u8; 16],
    first_code: [u32; 16],
    first_symbol: [usize; 16],
    symbols: Vec<u8>,
}

impl HuffmanTable {
    fn new(counts: [u8; 16], symbols: Vec<u8>) -> Result<Self, LoadError> {
        let expected: usize = counts.iter().map(|&count| usize::from(count)).sum();
        if expected != symbols.len() {
            return Err(LoadError::Corrupt);
        }
        let mut first_code = [0u32; 16];
        let mut first_symbol = [0usize; 16];
        let mut code = 0u32;
        let mut symbol_index = 0usize;
        for length in 0..16 {
            let count = u32::from(counts[length]);
            if code + count > (1u32 << (length + 1)) {
                return Err(LoadError::Corrupt);
            }
            first_code[length] = code;
            first_symbol[length] = symbol_index;
            code = (code + count) << 1;
            symbol_index += count as usize;
        }
        Ok(Self {
            counts,
            first_code,
            first_symbol,
            symbols,
        })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u8, LoadError> {
        let mut code = 0u32;
        for length in 0..16 {
            code = (code << 1) | reader.read_bits(1)?;
            let count = u32::from(self.counts[length]);
            let first = self.first_code[length];
            if code >= first && code - first < count {
                let index = self.first_symbol[length] + (code - first) as usize;
                return self.symbols.get(index).copied().ok_or(LoadError::Corrupt);
            }
        }
        Err(LoadError::Corrupt)
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buffer: u32,
    bits: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self {
            data,
            pos,
            buffer: 0,
            bits: 0,
        }
    }

    fn next_byte(&mut self) -> Result<u8, LoadError> {
        let byte = *self.data.get(self.pos).ok_or(LoadError::Corrupt)?;
        if byte != 0xFF {
            self.pos += 1;
            return Ok(byte);
        }
        let next = *self.data.get(self.pos + 1).ok_or(LoadError::Corrupt)?;
        if next == 0x00 {
            self.pos += 2;
            return Ok(0xFF);
        }
        Err(LoadError::Corrupt)
    }

    fn fill(&mut self, need: u8) -> Result<(), LoadError> {
        while self.bits < need {
            let byte = self.next_byte()?;
            self.buffer = (self.buffer << 8) | u32::from(byte);
            self.bits += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, count: u8) -> Result<u32, LoadError> {
        if count == 0 {
            return Ok(0);
        }
        if count > 16 {
            return Err(LoadError::Corrupt);
        }
        self.fill(count)?;
        let shift = self.bits - count;
        let mask = (1u32 << count) - 1;
        let value = (self.buffer >> shift) & mask;
        self.bits = shift;
        self.buffer &= if shift == 0 { 0 } else { (1u32 << shift) - 1 };
        Ok(value)
    }
}

fn read_u8(data: &[u8], pos: &mut usize) -> Result<u8, LoadError> {
    let byte = *data.get(*pos).ok_or(LoadError::Corrupt)?;
    *pos += 1;
    Ok(byte)
}

fn read_segment<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], LoadError> {
    let length = usize::from(u16::from_be_bytes([
        read_u8(data, pos)?,
        read_u8(data, pos)?,
    ]));
    if length < 2 {
        return Err(LoadError::Corrupt);
    }
    let end = (*pos).checked_add(length - 2).ok_or(LoadError::Corrupt)?;
    let segment = data.get(*pos..end).ok_or(LoadError::Corrupt)?;
    *pos = end;
    Ok(segment)
}

fn next_marker(data: &[u8], pos: &mut usize) -> Result<u8, LoadError> {
    if read_u8(data, pos)? != 0xFF {
        return Err(LoadError::Corrupt);
    }
    loop {
        let marker = read_u8(data, pos)?;
        if marker == 0xFF {
            continue;
        }
        if marker == 0x00 {
            return Err(LoadError::Corrupt);
        }
        return Ok(marker);
    }
}

fn parse_dht(segment: &[u8], tables: &mut [Option<HuffmanTable>; 4]) -> Result<(), LoadError> {
    let mut pos = 0usize;
    while pos < segment.len() {
        let class_and_table = segment[pos];
        pos += 1;
        if segment.len() - pos < 16 {
            return Err(LoadError::Corrupt);
        }
        let mut counts = [0u8; 16];
        counts.copy_from_slice(&segment[pos..pos + 16]);
        pos += 16;
        let count: usize = counts.iter().map(|&value| usize::from(value)).sum();
        if count > 256 || segment.len() - pos < count {
            return Err(LoadError::Corrupt);
        }
        let symbols = segment[pos..pos + count].to_vec();
        pos += count;
        let class = class_and_table >> 4;
        let index = usize::from(class_and_table & 0x0F);
        if class == 0 {
            if index >= tables.len() {
                return Err(LoadError::Corrupt);
            }
            if symbols.iter().any(|&symbol| symbol > 16) {
                return Err(LoadError::Corrupt);
            }
            tables[index] = Some(HuffmanTable::new(counts, symbols)?);
        }
    }
    Ok(())
}

pub(crate) fn decode<F>(
    data: &[u8],
    expected_rows: usize,
    expected_columns: usize,
    mut on_sample: F,
) -> Result<(), LoadError>
where
    F: FnMut(u16) -> Result<(), LoadError>,
{
    if data.len() < 2 || data[0] != 0xFF || data[1] != MARKER_SOI {
        return Err(LoadError::Unsupported);
    }

    let mut pos = 2usize;
    let mut precision = 0u8;
    let mut width = 0usize;
    let mut height = 0usize;
    let mut component_id = 0u8;
    let mut dc_tables: [Option<HuffmanTable>; 4] = Default::default();
    let mut restart_interval = 0u16;
    let mut scan_table = 0usize;

    loop {
        let marker = next_marker(data, &mut pos)?;
        match marker {
            MARKER_EOI => return Err(LoadError::Corrupt),
            MARKER_SOF3 => {
                if width != 0 {
                    return Err(LoadError::Corrupt);
                }
                let segment = read_segment(data, &mut pos)?;
                if segment.len() < 6 {
                    return Err(LoadError::Corrupt);
                }
                if segment[5] != 1 {
                    return Err(LoadError::Unsupported);
                }
                if segment.len() != 9 {
                    return Err(LoadError::Corrupt);
                }
                if segment[7] != 0x11 {
                    return Err(LoadError::Unsupported);
                }
                precision = segment[0];
                if !(2..=16).contains(&precision) {
                    return Err(LoadError::Unsupported);
                }
                height = usize::from(u16::from_be_bytes([segment[1], segment[2]]));
                width = usize::from(u16::from_be_bytes([segment[3], segment[4]]));
                if width == 0 || height == 0 {
                    return Err(LoadError::Corrupt);
                }
                if width != expected_columns || height != expected_rows {
                    return Err(LoadError::Corrupt);
                }
                component_id = segment[6];
            }
            MARKER_DHT => {
                let segment = read_segment(data, &mut pos)?;
                parse_dht(segment, &mut dc_tables)?;
            }
            MARKER_DRI => {
                let segment = read_segment(data, &mut pos)?;
                if segment.len() != 2 {
                    return Err(LoadError::Corrupt);
                }
                restart_interval = u16::from_be_bytes([segment[0], segment[1]]);
            }
            MARKER_SOS => {
                if width == 0 {
                    return Err(LoadError::Corrupt);
                }
                let segment = read_segment(data, &mut pos)?;
                if segment.is_empty() {
                    return Err(LoadError::Corrupt);
                }
                if segment[0] != 1 {
                    return Err(LoadError::Unsupported);
                }
                if segment.len() != 6 {
                    return Err(LoadError::Corrupt);
                }
                if segment[1] != component_id {
                    return Err(LoadError::Corrupt);
                }
                let table = usize::from(segment[2] >> 4);
                if table >= dc_tables.len() {
                    return Err(LoadError::Corrupt);
                }
                scan_table = table;
                if segment[3] != 1 || segment[4] != 0 || segment[5] != 0 {
                    return Err(LoadError::Unsupported);
                }
                break;
            }
            0xC0..=0xCF => return Err(LoadError::Unsupported),
            0xD0..=0xD7 | 0xD8 | 0x01 => return Err(LoadError::Corrupt),
            _ => {
                let _ = read_segment(data, &mut pos)?;
            }
        }
    }

    if restart_interval != 0 {
        return Err(LoadError::Unsupported);
    }
    let table = dc_tables[scan_table].as_ref().ok_or(LoadError::Corrupt)?;
    let mut reader = BitReader::new(data, pos);
    let mut previous_column = 0u16;

    for y in 0..height {
        let mut previous = 0u16;
        for x in 0..width {
            let category = table.decode(&mut reader)?;
            let difference = if category == 0 {
                0i32
            } else if category == 16 {
                // Table H.2: the modular difference 32768 has no appended
                // bits and is only valid at full 16-bit precision.
                if precision != 16 {
                    return Err(LoadError::Corrupt);
                }
                32768
            } else if category <= 15 {
                let bits = reader.read_bits(category)? as i32;
                if bits < (1i32 << (category - 1)) {
                    bits - ((1i32 << category) - 1)
                } else {
                    bits
                }
            } else {
                return Err(LoadError::Corrupt);
            };
            let prediction = if x == 0 {
                if y == 0 {
                    1i32 << (precision - 1)
                } else {
                    i32::from(previous_column)
                }
            } else {
                i32::from(previous)
            };
            let sample = ((prediction + difference) & 0xFFFF) as u16;
            if x == 0 {
                previous_column = sample;
            }
            previous = sample;
            on_sample(sample)?;
        }
    }

    Ok(())
}
