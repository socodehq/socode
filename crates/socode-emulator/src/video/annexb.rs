//! H.264 Annex-B byte streams (what Android's `MediaCodec` emits) to the
//! length-prefixed form VideoToolbox decodes ("H.264 to NV12 with
//! VideoToolbox" in task.md). Emulation-prevention bytes stay in.

/// NAL unit types SOCode looks at.
pub const NAL_SLICE: u8 = 1;
pub const NAL_IDR: u8 = 5;
pub const NAL_SEI: u8 = 6;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;
pub const NAL_AUD: u8 = 9;

pub fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map(|b| b & 0x1F).unwrap_or(0)
}

/// Splits on `00 00 01` start codes (a preceding `00` makes the 4-byte
/// form); trailing zero bytes belong to the next start code. Bytes before
/// the first start code are ignored.
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map(|next| next - 3).unwrap_or(data.len());
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            units.push(&data[start..end]);
        }
    }
    units
}

/// The SPS and every PPS of a configuration, without start codes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParameterSets {
    pub sps: Vec<u8>,
    pub pps: Vec<Vec<u8>>,
}

impl ParameterSets {
    pub fn is_complete(&self) -> bool {
        !self.sps.is_empty() && !self.pps.is_empty()
    }

    /// Reads the SPS and PPS out of an Annex-B buffer; `None` without both.
    pub fn from_annexb(data: &[u8]) -> Option<ParameterSets> {
        let mut sets = ParameterSets::default();
        for nal in nal_units(data) {
            match nal_type(nal) {
                NAL_SPS if sets.sps.is_empty() => sets.sps = nal.to_vec(),
                NAL_PPS => sets.pps.push(nal.to_vec()),
                _ => {}
            }
        }
        sets.is_complete().then_some(sets)
    }
}

/// A frame ready for VideoToolbox.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AvccFrame {
    /// NAL units with 4-byte big-endian length prefixes.
    pub data: Vec<u8>,
    /// An inline SPS/PPS in the frame: a configuration update.
    pub parameter_sets: Option<ParameterSets>,
    /// It holds an IDR slice.
    pub idr: bool,
}

/// Converts one Annex-B frame: SPS, PPS and AUD units are dropped (an
/// inline SPS/PPS is returned as an update), the rest gets length prefixes.
pub fn frame_to_avcc(data: &[u8]) -> AvccFrame {
    let mut frame = AvccFrame::default();
    let mut sets = ParameterSets::default();
    for nal in nal_units(data) {
        match nal_type(nal) {
            NAL_SPS => sets.sps = nal.to_vec(),
            NAL_PPS => sets.pps.push(nal.to_vec()),
            NAL_AUD => {}
            kind => {
                if kind == NAL_IDR {
                    frame.idr = true;
                }
                frame
                    .data
                    .extend_from_slice(&(nal.len() as u32).to_be_bytes());
                frame.data.extend_from_slice(nal);
            }
        }
    }
    if sets.is_complete() {
        frame.parameter_sets = Some(sets);
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        let data = [
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1F, // SPS, 4-byte start
            0, 0, 1, 0x68, 0xCE, 0x3C, 0x80, // PPS, 3-byte start
            0, 0, 0, 1, 0x65, 0x88, 0x00, 0x00, 0x03, 0x01, // IDR with emulation prevention
            0, 0, // trailing zeros
        ];
        let units = nal_units(&data);
        assert_eq!(units.len(), 3);
        assert_eq!(units[0], &[0x67, 0x42, 0x00, 0x1F]);
        assert_eq!(units[1], &[0x68, 0xCE, 0x3C, 0x80]);
        assert_eq!(units[2], &[0x65, 0x88, 0x00, 0x00, 0x03, 0x01]);
        assert_eq!(nal_type(units[2]), NAL_IDR);
        let sets = ParameterSets::from_annexb(&data).unwrap();
        assert_eq!(sets.sps, vec![0x67, 0x42, 0x00, 0x1F]);
        assert_eq!(sets.pps, vec![vec![0x68, 0xCE, 0x3C, 0x80]]);
        assert!(nal_units(&[1, 2, 3]).is_empty());
        assert!(ParameterSets::from_annexb(&[0, 0, 1, 0x67, 1]).is_none());
    }

    #[test]
    fn frames_become_length_prefixed() {
        let data = [
            0, 0, 0, 1, 0x09, 0xF0, // AUD
            0, 0, 0, 1, 0x67, 1, 2, // SPS
            0, 0, 0, 1, 0x68, 3, // PPS
            0, 0, 0, 1, 0x06, 5, // SEI
            0, 0, 1, 0x65, 7, 8, 9, // IDR
        ];
        let frame = frame_to_avcc(&data);
        assert!(frame.idr);
        assert_eq!(
            frame.data,
            vec![0, 0, 0, 2, 0x06, 5, 0, 0, 0, 4, 0x65, 7, 8, 9]
        );
        let sets = frame.parameter_sets.unwrap();
        assert_eq!(sets.sps, vec![0x67, 1, 2]);
        let delta = frame_to_avcc(&[0, 0, 1, 0x41, 1, 2]);
        assert!(!delta.idr);
        assert!(delta.parameter_sets.is_none());
        assert_eq!(delta.data, vec![0, 0, 0, 3, 0x41, 1, 2]);
    }
}
