//! Reading a HID report descriptor far enough to find a headset's telephony
//! buttons and LEDs.
//!
//! A headset describes its reports in a descriptor: which bit of which report
//! is "Hook Switch", which is "Phone Mute", which output bit lights the Off-Hook
//! LED. Vendors lay these out differently, so the offsets are read from the
//! device rather than assumed. Only the items that place one-bit fields are
//! interpreted here; collections, physical units and other global state are
//! skipped, because they do not change where a bit lands.

/// A usage as one 32-bit value: the page in the high 16 bits, the id in the low.
pub type Usage = u32;

/// `page << 16 | id`.
pub const fn usage(page: u16, id: u16) -> Usage {
    ((page as u32) << 16) | id as u32
}

/// Which report direction a field belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}

/// One single-bit, variable field: a button (input) or an LED (output).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitField {
    /// 0 when the device does not use report ids.
    pub report_id: u8,
    /// Bit position of this field within the report payload, after the id byte.
    pub bit: u32,
    pub usage: Usage,
    /// The field's main item has No Preferred State (bit 5). A control like
    /// that springs back to its neutral value when released, so it reports a
    /// press as 1 and the release as 0. Such a control is a momentary or
    /// toggle control; a field with a preferred state is a level that stays
    /// where the switch is (an off-hook switch stays 1 while lifted).
    pub momentary: bool,
}

/// The one-bit variable fields of a device's reports, in descriptor order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    pub inputs: Vec<BitField>,
    pub outputs: Vec<BitField>,
    /// Payload bits per report, `(direction, report_id, bits)`, so an output
    /// report can be sized to the descriptor.
    pub report_bits: Vec<(Direction, u8, u32)>,
}

impl Layout {
    /// Parse a report descriptor. Malformed trailing items end the parse
    /// without an error: whatever was read before them is still usable.
    pub fn parse(descriptor: &[u8]) -> Self {
        let mut out = Layout::default();
        let mut page: u16 = 0;
        let mut report_id: u8 = 0;
        let mut report_size: u32 = 0;
        let mut report_count: u32 = 0;
        let mut usages: Vec<Usage> = Vec::new();
        let mut usage_min: Option<u32> = None;
        let mut usage_max: Option<u32> = None;
        let mut stack: Vec<(u16, u8, u32, u32)> = Vec::new();
        // Next free payload bit per (direction, report id).
        let mut cursors: Vec<(Direction, u8, u32)> = Vec::new();

        let mut i = 0;
        while i < descriptor.len() {
            let prefix = descriptor[i];
            if prefix == 0xFE {
                // Long item: a size byte, a tag byte, then the data.
                let Some(&len) = descriptor.get(i + 1) else {
                    break;
                };
                i += 3 + len as usize;
                continue;
            }
            let size = match prefix & 0x03 {
                3 => 4,
                n => n as usize,
            };
            let kind = (prefix >> 2) & 0x03;
            let tag = prefix >> 4;
            let Some(data) = descriptor.get(i + 1..i + 1 + size) else {
                break;
            };
            let value = data
                .iter()
                .rev()
                .fold(0u32, |acc, b| (acc << 8) | *b as u32);
            i += 1 + size;

            match kind {
                // Main.
                0 => {
                    let flags = value;
                    let constant = flags & 0x01 != 0;
                    let variable = flags & 0x02 != 0;
                    // Bit 5: 1 is No Preferred State, a momentary control.
                    let momentary = flags & 0x20 != 0;
                    let direction = match tag {
                        0x8 => Some(Direction::Input),
                        0x9 => Some(Direction::Output),
                        _ => None,
                    };
                    if let Some(direction) = direction {
                        if !constant && variable && report_size == 1 {
                            let ids = expand_usages(&usages, usage_min, usage_max);
                            let base = cursor(&cursors, direction, report_id);
                            for n in 0..report_count {
                                let u = ids
                                    .get(n as usize)
                                    .or(ids.last())
                                    .copied()
                                    .unwrap_or(usage(page, 0));
                                let field = BitField {
                                    report_id,
                                    bit: base + n,
                                    usage: u,
                                    momentary,
                                };
                                match direction {
                                    Direction::Input => out.inputs.push(field),
                                    Direction::Output => out.outputs.push(field),
                                }
                            }
                        }
                        advance(
                            &mut cursors,
                            &mut out.report_bits,
                            direction,
                            report_id,
                            report_size * report_count,
                        );
                    }
                    // Every main item clears the local state (usages), but not
                    // the globals.
                    usages.clear();
                    usage_min = None;
                    usage_max = None;
                }
                // Global.
                1 => match tag {
                    0x0 => page = value as u16,
                    0x7 => report_size = value,
                    0x8 => report_id = value as u8,
                    0x9 => report_count = value,
                    0xA => stack.push((page, report_id, report_size, report_count)),
                    0xB => {
                        if let Some((p, r, s, c)) = stack.pop() {
                            page = p;
                            report_id = r;
                            report_size = s;
                            report_count = c;
                        }
                    }
                    _ => {}
                },
                // Local.
                2 => match tag {
                    0x0 => usages.push(full_usage(page, value, size)),
                    0x1 => usage_min = Some(full_usage(page, value, size)),
                    0x2 => usage_max = Some(full_usage(page, value, size)),
                    _ => {}
                },
                _ => {}
            }
        }
        out
    }

    /// Payload length in bytes of the input or output report `id`, or `None`
    /// when the descriptor does not declare it.
    pub fn report_len(&self, direction: Direction, id: u8) -> Option<usize> {
        self.report_bits
            .iter()
            .filter(|(d, r, _)| *d == direction && *r == id)
            .map(|(_, _, bits)| (*bits as usize).div_ceil(8))
            .max()
    }

    /// The report id a device prefixes its reports with, if it uses ids.
    pub fn uses_report_ids(&self) -> bool {
        self.report_bits.iter().any(|(_, r, _)| *r != 0)
    }
}

/// `usage` with the page taken from the item when it is a short usage, or from
/// the 4-byte item itself when it is an extended usage.
fn full_usage(page: u16, value: u32, size: usize) -> Usage {
    if size == 4 {
        value
    } else {
        usage(page, value as u16)
    }
}

/// Usages named by `Usage` items plus any `Usage Minimum`..`Usage Maximum`
/// range, in the order the descriptor lists them.
fn expand_usages(list: &[Usage], min: Option<u32>, max: Option<u32>) -> Vec<Usage> {
    let mut out = list.to_vec();
    if let (Some(lo), Some(hi)) = (min, max) {
        let page = lo & 0xFFFF_0000;
        let (lo, hi) = (lo & 0xFFFF, hi & 0xFFFF);
        if lo <= hi {
            out.extend((lo..=hi).map(|id| page | id));
        }
    }
    out
}

fn cursor(cursors: &[(Direction, u8, u32)], direction: Direction, id: u8) -> u32 {
    cursors
        .iter()
        .find(|(d, r, _)| *d == direction && *r == id)
        .map_or(0, |(_, _, bits)| *bits)
}

fn advance(
    cursors: &mut Vec<(Direction, u8, u32)>,
    report_bits: &mut Vec<(Direction, u8, u32)>,
    direction: Direction,
    id: u8,
    bits: u32,
) {
    let next = match cursors
        .iter_mut()
        .find(|(d, r, _)| *d == direction && *r == id)
    {
        Some(entry) => {
            entry.2 += bits;
            entry.2
        }
        None => {
            cursors.push((direction, id, bits));
            bits
        }
    };
    match report_bits
        .iter_mut()
        .find(|(d, r, _)| *d == direction && *r == id)
    {
        Some(entry) => entry.2 = next,
        None => report_bits.push((direction, id, next)),
    }
}

/// Read bit `bit` of a report payload (LSB-first within each byte, as HID
/// lays them out).
pub fn bit_at(payload: &[u8], bit: u32) -> bool {
    payload
        .get((bit / 8) as usize)
        .is_some_and(|b| (b >> (bit % 8)) & 1 == 1)
}

/// Set bit `bit` in a payload, growing it with zeros as needed.
pub fn set_bit(payload: &mut Vec<u8>, bit: u32, on: bool) {
    let idx = (bit / 8) as usize;
    if payload.len() <= idx {
        payload.resize(idx + 1, 0);
    }
    let mask = 1u8 << (bit % 8);
    if on {
        payload[idx] |= mask;
    } else {
        payload[idx] &= !mask;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Usage Page (Telephony 0x0B), Usage (Hook Switch 0x20), Usage (Phone
    // Mute 0x2F), Logical 0..1, Report Size 1, Report Count 2, Input (Data,
    // Var, Abs), then Report Count 1, Output with Usage Page LED (0x08),
    // Usage Off-Hook 0x17.
    const HEADSET: &[u8] = &[
        0x05, 0x0B, // Usage Page (Telephony)
        0x09, 0x20, // Usage (Hook Switch)
        0x09, 0x2F, // Usage (Phone Mute)
        0x15, 0x00, // Logical Minimum 0
        0x25, 0x01, // Logical Maximum 1
        0x75, 0x01, // Report Size 1
        0x95, 0x02, // Report Count 2
        0x81, 0x02, // Input (Data, Variable, Absolute)
        0x95, 0x06, // Report Count 6 (padding)
        0x81, 0x03, // Input (Constant, Variable)
        0x05, 0x08, // Usage Page (LEDs)
        0x09, 0x17, // Usage (Off-Hook)
        0x09, 0x18, // Usage (Ring)
        0x95, 0x02, // Report Count 2
        0x91, 0x02, // Output (Data, Variable, Absolute)
        0xC0, // End Collection
    ];

    #[test]
    fn finds_the_telephony_buttons_at_their_bit_offsets() {
        let layout = Layout::parse(HEADSET);
        assert_eq!(
            layout.inputs,
            vec![
                BitField {
                    report_id: 0,
                    bit: 0,
                    usage: usage(0x0B, 0x20),
                    momentary: false,
                },
                BitField {
                    report_id: 0,
                    bit: 1,
                    usage: usage(0x0B, 0x2F),
                    momentary: false,
                },
            ]
        );
    }

    /// The same two buttons, but reported as momentary controls: the main item
    /// is Input (Data, Variable, No Preferred State).
    const MOMENTARY: &[u8] = &[
        0x05, 0x0B, // Usage Page (Telephony)
        0x09, 0x20, // Usage (Hook Switch)
        0x09, 0x2F, // Usage (Phone Mute)
        0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x02, // Logical 0..1, 1 bit, 2 fields
        0x81, 0x22, // Input (Data, Variable, Absolute, No Preferred)
    ];

    #[test]
    fn the_preferred_state_flag_tells_a_level_from_a_momentary_control() {
        let level = Layout::parse(HEADSET);
        assert!(level.inputs.iter().all(|f| !f.momentary));
        let momentary = Layout::parse(MOMENTARY);
        assert_eq!(momentary.inputs.len(), 2);
        assert!(momentary.inputs.iter().all(|f| f.momentary));
        assert_eq!(momentary.inputs[0].usage, usage(0x0B, 0x20));
    }

    #[test]
    fn padding_is_skipped_but_still_takes_bits() {
        let layout = Layout::parse(HEADSET);
        // Two buttons, six constant bits of padding, then the LEDs.
        assert_eq!(layout.outputs[0].bit, 0);
        assert_eq!(layout.outputs[0].usage, usage(0x08, 0x17));
        assert_eq!(layout.outputs[1].usage, usage(0x08, 0x18));
        assert_eq!(layout.report_len(Direction::Input, 0), Some(1));
        assert_eq!(layout.report_len(Direction::Output, 0), Some(1));
    }

    #[test]
    fn report_ids_give_each_report_its_own_bit_counter() {
        let desc = [
            0x05, 0x0B, 0x85, 0x01, // Report ID 1
            0x09, 0x2F, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, // Input bit 0
            0x85, 0x02, // Report ID 2
            0x09, 0x21, 0x75, 0x01, 0x95, 0x01, 0x81, 0x02, // Flash, bit 0
        ];
        let layout = Layout::parse(&desc);
        assert!(layout.uses_report_ids());
        assert_eq!(
            layout.inputs[0],
            BitField {
                report_id: 1,
                bit: 0,
                usage: usage(0x0B, 0x2F),
                momentary: false,
            }
        );
        assert_eq!(
            layout.inputs[1],
            BitField {
                report_id: 2,
                bit: 0,
                usage: usage(0x0B, 0x21),
                momentary: false,
            }
        );
    }

    #[test]
    fn usage_ranges_expand_to_one_usage_per_bit() {
        let desc = [
            0x05, 0x08, 0x19, 0x17, 0x29, 0x18, // Usage Min 0x17, Max 0x18
            0x75, 0x01, 0x95, 0x02, 0x91, 0x02,
        ];
        let layout = Layout::parse(&desc);
        assert_eq!(layout.outputs.len(), 2);
        assert_eq!(layout.outputs[1].usage, usage(0x08, 0x18));
    }

    #[test]
    fn truncated_descriptor_keeps_what_was_read() {
        let layout = Layout::parse(&HEADSET[..HEADSET.len() - 5]);
        assert_eq!(layout.inputs.len(), 2);
    }

    #[test]
    fn bit_helpers_are_lsb_first() {
        let mut p = Vec::new();
        set_bit(&mut p, 0, true);
        set_bit(&mut p, 9, true);
        assert_eq!(p, vec![0x01, 0x02]);
        assert!(bit_at(&p, 9));
        assert!(!bit_at(&p, 8));
        set_bit(&mut p, 0, false);
        assert_eq!(p, vec![0x00, 0x02]);
    }
}
