use layer_core::authored::text::FontDescriptor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolEncoding {
    Wingdings,
    Wingdings2,
    Wingdings3,
    Webdings,
    Symbol,
}

impl SymbolEncoding {
    pub fn for_font(name: &str) -> Option<Self> {
        let key: String = name
            .trim()
            .chars()
            .filter(|ch| !matches!(ch, ' ' | '-' | '_'))
            .flat_map(char::to_lowercase)
            .collect();
        match key.as_str() {
            "wingdings" | "wingdingsregular" | "wingdingsmt" => Some(Self::Wingdings),
            "wingdings2" | "wingdings2regular" | "wingdings2mt" => Some(Self::Wingdings2),
            "wingdings3" | "wingdings3regular" | "wingdings3mt" => Some(Self::Wingdings3),
            "webdings" | "webdingsregular" | "webdingsmt" => Some(Self::Webdings),
            "symbol" | "symbolregular" | "symbolmt" | "symbolps" => Some(Self::Symbol),
            _ => None,
        }
    }

    pub fn for_descriptor(desc: &FontDescriptor) -> Option<Self> {
        if desc.catalog.is_some() {
            return None;
        }
        desc.families
            .first()
            .map(AsRef::as_ref)
            .or(desc.postscript.as_deref())
            .and_then(Self::for_font)
    }

    pub fn map_char(self, ch: char) -> char {
        let code = u32::from(ch);
        let offset = match code {
            0x20..=0xFF => code - 0x20,
            0xF020..=0xF0FF => code - 0xF020,
            _ => return ch,
        };
        let mapped = self.table()[offset as usize];
        char::from_u32(mapped).filter(|_| mapped != 0).unwrap_or(ch)
    }

    fn table(self) -> &'static [u32; 224] {
        match self {
            Self::Wingdings => &WINGDINGS,
            Self::Wingdings2 => &WINGDINGS_2,
            Self::Wingdings3 => &WINGDINGS_3,
            Self::Webdings => &WEBDINGS,
            Self::Symbol => &SYMBOL,
        }
    }
}

const WINGDINGS: [u32; 224] = [
    0x20, 0x1F589, 0x2702, 0x2701, 0x1F453, 0x1F56D, 0x1F56E, 0x1F56F, 0x1F57F, 0x2706, 0x1F582, 0x1F583, 0x1F4EA, 0x1F4EB, 0x1F4EC, 0x1F4ED,
    0x1F5C0, 0x1F5C1, 0x1F5CE, 0x1F5CF, 0x1F5D0, 0x1F5C4, 0x23F3, 0x1F5AE, 0x1F5B0, 0x1F5B2, 0x1F5B3, 0x1F5B4, 0x1F5AB, 0x1F5AC, 0x2707, 0x270D,
    0x1F58E, 0x270C, 0x1F58F, 0x1F44D, 0x1F44E, 0x261C, 0x261E, 0x261D, 0x1F597, 0x1F590, 0x263A, 0x1F610, 0x2639, 0x1F4A3, 0x1F571, 0x1F3F3,
    0x1F3F1, 0x2708, 0x263C, 0x1F322, 0x2744, 0x1F546, 0x271E, 0x1F548, 0x2720, 0x2721, 0x262A, 0x262F, 0x1F549, 0x2638, 0x2648, 0x2649,
    0x264A, 0x264B, 0x264C, 0x264D, 0x264E, 0x264F, 0x2650, 0x2651, 0x2652, 0x2653, 0x1F670, 0x1F675, 0x26AB, 0x1F53E, 0x25FC, 0x1F78F,
    0x1F790, 0x2751, 0x2752, 0x1F79F, 0x29EB, 0x25C6, 0x2756, 0x1F799, 0x2327, 0x2BB9, 0x2318, 0x1F3F5, 0x1F3F6, 0x1F676, 0x1F677, 0,
    0x1F10B, 0x2780, 0x2781, 0x2782, 0x2783, 0x2784, 0x2785, 0x2786, 0x2787, 0x2788, 0x2789, 0x1F10C, 0x278A, 0x278B, 0x278C, 0x278D,
    0x278E, 0x278F, 0x2790, 0x2791, 0x2792, 0x2793, 0x1F662, 0x1F660, 0x1F661, 0x1F663, 0x1F65E, 0x1F65C, 0x1F65D, 0x1F65F, 0x2219, 0x2022,
    0x2B1D, 0x2B58, 0x1F786, 0x1F788, 0x1F78A, 0x1F78B, 0x1F53F, 0x25AA, 0x1F78E, 0x1F7C1, 0x1F7C5, 0x2605, 0x1F7CB, 0x1F7CF, 0x1F7D3, 0x1F7D1,
    0x2BD0, 0x2316, 0x2BCE, 0x2BCF, 0x2BD1, 0x272A, 0x2730, 0x1F550, 0x1F551, 0x1F552, 0x1F553, 0x1F554, 0x1F555, 0x1F556, 0x1F557, 0x1F558,
    0x1F559, 0x1F55A, 0x1F55B, 0x2BB0, 0x2BB1, 0x2BB2, 0x2BB3, 0x2BB4, 0x2BB5, 0x2BB6, 0x2BB7, 0x1F66A, 0x1F66B, 0x1F655, 0x1F654, 0x1F657,
    0x1F656, 0x1F650, 0x1F651, 0x1F652, 0x1F653, 0x232B, 0x2326, 0x2B98, 0x2B9A, 0x2B99, 0x2B9B, 0x2B88, 0x2B8A, 0x2B89, 0x2B8B, 0x1F868,
    0x1F86A, 0x1F869, 0x1F86B, 0x1F86C, 0x1F86D, 0x1F86F, 0x1F86E, 0x1F878, 0x1F87A, 0x1F879, 0x1F87B, 0x1F87C, 0x1F87D, 0x1F87F, 0x1F87E, 0x21E6,
    0x21E8, 0x21E7, 0x21E9, 0x2B04, 0x21F3, 0x2B01, 0x2B00, 0x2B03, 0x2B02, 0x1F8AC, 0x1F8AD, 0x1F5F6, 0x2713, 0x1F5F7, 0x1F5F9, 0,
];

const WINGDINGS_2: [u32; 224] = [
    0x20, 0x1F58A, 0x1F58B, 0x1F58C, 0x1F58D, 0x2704, 0x2700, 0x1F57E, 0x1F57D, 0x1F5C5, 0x1F5C6, 0x1F5C7, 0x1F5C8, 0x1F5C9, 0x1F5CA, 0x1F5CB,
    0x1F5CC, 0x1F5CD, 0x1F4CB, 0x1F5D1, 0x1F5D4, 0x1F5B5, 0x1F5B6, 0x1F5B7, 0x1F5B8, 0x1F5AD, 0x1F5AF, 0x1F5B1, 0x1F592, 0x1F593, 0x1F598, 0x1F599,
    0x1F59A, 0x1F59B, 0x1F448, 0x1F449, 0x1F59C, 0x1F59D, 0x1F59E, 0x1F59F, 0x1F5A0, 0x1F5A1, 0x1F446, 0x1F447, 0x1F5A2, 0x1F5A3, 0x1F591, 0x1F5F4,
    0x1F5F8, 0x1F5F5, 0x2611, 0x2BBD, 0x2612, 0x2BBE, 0x2BBF, 0x1F6C7, 0, 0x1F671, 0x1F674, 0x1F672, 0x1F673, 0x203D, 0x1F679, 0x1F67A,
    0x1F67B, 0x1F666, 0x1F664, 0x1F665, 0x1F667, 0x1F65A, 0x1F658, 0x1F659, 0x1F65B, 0x24EA, 0x2460, 0x2461, 0x2462, 0x2463, 0x2464, 0x2465,
    0x2466, 0x2467, 0x2468, 0x2469, 0x24FF, 0x2776, 0x2777, 0x2778, 0x2779, 0x277A, 0x277B, 0x277C, 0x277D, 0x277E, 0x277F, 0,
    0x2609, 0x1F315, 0x263D, 0x263E, 0x2E3F, 0x271D, 0x1F547, 0x1F55C, 0x1F55D, 0x1F55E, 0x1F55F, 0x1F560, 0x1F561, 0x1F562, 0x1F563, 0x1F564,
    0x1F565, 0x1F566, 0x1F567, 0x1F668, 0x1F669, 0x22C5, 0x1F784, 0x2981, 0x25CF, 0x25CB, 0x1F785, 0x1F787, 0x1F789, 0x2299, 0x29BF, 0x1F78C,
    0x1F78D, 0x25FE, 0x25A0, 0x25A1, 0x1F791, 0x1F792, 0x1F793, 0x1F794, 0x25A3, 0x1F795, 0x1F796, 0x1F797, 0x1F798, 0x2B29, 0x2B25, 0x25C7,
    0x1F79A, 0x25C8, 0x1F79B, 0x1F79C, 0x1F79D, 0x1F79E, 0x2B2A, 0x2B27, 0x25CA, 0x1F7A0, 0x25D6, 0x25D7, 0x2BCA, 0x2BCB, 0x2BC0, 0x2BC1,
    0x2B1F, 0x2BC2, 0x2B23, 0x2B22, 0x2BC3, 0x2BC4, 0x1F7A1, 0x1F7A2, 0x1F7A3, 0x1F7A4, 0x1F7A5, 0x1F7A6, 0x1F7A7, 0x1F7A8, 0x1F7A9, 0x1F7AA,
    0x1F7AB, 0x1F7AC, 0x1F7AD, 0x1F7AE, 0x1F7AF, 0x1F7B0, 0x1F7B1, 0x1F7B2, 0x1F7B3, 0x1F7B4, 0x1F7B5, 0x1F7B6, 0x1F7B7, 0x1F7B8, 0x1F7B9, 0x1F7BA,
    0x1F7BB, 0x1F7BC, 0x1F7BD, 0x1F7BE, 0x1F7BF, 0x1F7C0, 0x1F7C2, 0x1F7C4, 0x1F7C6, 0x1F7C9, 0x1F7CA, 0x2736, 0x1F7CC, 0x1F7CE, 0x1F7D0, 0x1F7D2,
    0x2739, 0x1F7C3, 0x1F7C7, 0x272F, 0x1F7CD, 0x1F7D4, 0x2BCC, 0x2BCD, 0x203B, 0x2042, 0, 0, 0, 0, 0, 0,
];

const WINGDINGS_3: [u32; 224] = [
    0x20, 0x2B60, 0x2B62, 0x2B61, 0x2B63, 0x2B66, 0x2B67, 0x2B69, 0x2B68, 0x2B70, 0x2B72, 0x2B71, 0x2B73, 0x2B76, 0x2B78, 0x2B7B,
    0x2B7D, 0x2B64, 0x2B65, 0x2B6A, 0x2B6C, 0x2B6B, 0x2B6D, 0x2B4D, 0x2BA0, 0x2BA1, 0x2BA2, 0x2BA3, 0x2BA4, 0x2BA5, 0x2BA6, 0x2BA7,
    0x2B90, 0x2B91, 0x2B92, 0x2B93, 0x2B80, 0x2B83, 0x2B7E, 0x2B7F, 0x2B84, 0x2B86, 0x2B85, 0x2B87, 0x2B8F, 0x2B8D, 0x2B8E, 0x2B8C,
    0x2B6E, 0x2B6F, 0x238B, 0x2324, 0x2303, 0x2325, 0x2423, 0x237D, 0x21EA, 0x2BB8, 0x1F8A0, 0x1F8A1, 0x1F8A2, 0x1F8A3, 0x1F8A4, 0x1F8A5,
    0x1F8A6, 0x1F8A7, 0x1F8A8, 0x1F8A9, 0x1F8AA, 0x1F8AB, 0x1F850, 0x1F852, 0x1F851, 0x1F853, 0x1F854, 0x1F855, 0x1F857, 0x1F856, 0x1F858, 0x1F859,
    0x25B2, 0x25BC, 0x25B3, 0x25BD, 0x25C0, 0x25B6, 0x25C1, 0x25B7, 0x25E3, 0x25E2, 0x25E4, 0x25E5, 0x1F780, 0x1F782, 0x1F781, 0,
    0x1F783, 0x2BC5, 0x2BC6, 0x2BC7, 0x2BC8, 0x2B9C, 0x2B9E, 0x2B9D, 0x2B9F, 0x1F810, 0x1F812, 0x1F811, 0x1F813, 0x1F814, 0x1F816, 0x1F815,
    0x1F817, 0x1F818, 0x1F81A, 0x1F819, 0x1F81B, 0x1F81C, 0x1F81E, 0x1F81D, 0x1F81F, 0x1F800, 0x1F802, 0x1F801, 0x1F803, 0x1F804, 0x1F806, 0x1F805,
    0x1F807, 0x1F808, 0x1F80A, 0x1F809, 0x1F80B, 0x1F820, 0x1F822, 0x1F824, 0x1F826, 0x1F828, 0x1F82A, 0x1F82C, 0x1F89C, 0x1F89D, 0x1F89E, 0x1F89F,
    0x1F82E, 0x1F830, 0x1F832, 0x1F834, 0x1F836, 0x1F838, 0x1F83A, 0x1F839, 0x1F83B, 0x1F898, 0x1F89A, 0x1F899, 0x1F89B, 0x1F83C, 0x1F83E, 0x1F83D,
    0x1F83F, 0x1F840, 0x1F842, 0x1F841, 0x1F843, 0x1F844, 0x1F846, 0x1F845, 0x1F847, 0x2BA8, 0x2BA9, 0x2BAA, 0x2BAB, 0x2BAC, 0x2BAD, 0x2BAE,
    0x2BAF, 0x1F860, 0x1F862, 0x1F861, 0x1F863, 0x1F864, 0x1F865, 0x1F867, 0x1F866, 0x1F870, 0x1F872, 0x1F871, 0x1F873, 0x1F874, 0x1F875, 0x1F877,
    0x1F876, 0x1F880, 0x1F882, 0x1F881, 0x1F883, 0x1F884, 0x1F885, 0x1F887, 0x1F886, 0x1F890, 0x1F892, 0x1F891, 0x1F893, 0x1F894, 0x1F896, 0x1F895,
    0x1F897, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

const WEBDINGS: [u32; 224] = [
    0x20, 0x1F577, 0x1F578, 0x1F572, 0x1F576, 0x1F3C6, 0x1F396, 0x1F587, 0x1F5E8, 0x1F5E9, 0x1F5F0, 0x1F5F1, 0x1F336, 0x1F397, 0x1F67E, 0x1F67C,
    0x1F5D5, 0x1F5D6, 0x1F5D7, 0x23F4, 0x23F5, 0x23F6, 0x23F7, 0x23EA, 0x23E9, 0x23EE, 0x23ED, 0x23F8, 0x23F9, 0x23FA, 0x1F5DA, 0x1F5F3,
    0x1F6E0, 0x1F3D7, 0x1F3D8, 0x1F3D9, 0x1F3DA, 0x1F3DC, 0x1F3ED, 0x1F3DB, 0x1F3E0, 0x1F3D6, 0x1F3DD, 0x1F6E3, 0x1F50D, 0x1F3D4, 0x1F441, 0x1F442,
    0x1F3DE, 0x1F3D5, 0x1F6E4, 0x1F3DF, 0x1F6F3, 0x1F56C, 0x1F56B, 0x1F568, 0x1F508, 0x1F394, 0x1F395, 0x1F5EC, 0x1F67D, 0x1F5ED, 0x1F5EA, 0x1F5EB,
    0x2B94, 0x2714, 0x1F6B2, 0x2B1C, 0x1F6E1, 0x1F4E6, 0x1F6F1, 0x2B1B, 0x1F691, 0x1F6C8, 0x1F6E9, 0x1F6F0, 0x1F7C8, 0x1F574, 0x2B24, 0x1F6E5,
    0x1F694, 0x1F5D8, 0x1F5D9, 0x2753, 0x1F6F2, 0x1F687, 0x1F68D, 0x26F3, 0, 0x2296, 0x1F6AD, 0x1F5EE, 0x23D0, 0x1F5EF, 0x1F5F2, 0,
    0x1F6B9, 0x1F6BA, 0x1F6C9, 0x1F6CA, 0x1F6BC, 0x1F47D, 0x1F3CB, 0x26F7, 0x1F3C2, 0x1F3CC, 0x1F3CA, 0x1F3C4, 0x1F3CD, 0x1F3CE, 0x1F698, 0x1F5E0,
    0x1F6E2, 0x1F4B0, 0x1F3F7, 0x1F4B3, 0x1F46A, 0x1F5E1, 0x1F5E2, 0x1F5E3, 0x272F, 0x1F584, 0x1F585, 0x1F583, 0x1F586, 0x1F5B9, 0x1F5BA, 0x1F5BB,
    0x1F575, 0x1F570, 0x1F5BD, 0x1F5BE, 0x1F4CB, 0x1F5D2, 0x1F5D3, 0x1F56E, 0x1F4DA, 0x1F5DE, 0x1F5DF, 0x1F5C3, 0x1F5C2, 0x1F5BC, 0x1F3AD, 0x1F39C,
    0x1F398, 0x1F399, 0x1F3A7, 0x1F4BF, 0x1F39E, 0x1F4F7, 0x1F39F, 0x1F3AC, 0x1F4FD, 0x1F4F9, 0x1F4FE, 0x1F4FB, 0x1F39A, 0x1F39B, 0x1F4FA, 0x1F4BB,
    0x1F5A5, 0x1F5A6, 0x1F5A7, 0x1F579, 0x1F3AE, 0x1F57B, 0x1F57C, 0x1F4DF, 0x1F581, 0x1F580, 0x1F5A8, 0x1F5A9, 0x1F5BF, 0x1F5AA, 0x1F5DC, 0x1F512,
    0x1F513, 0x1F5DD, 0x1F4E5, 0x1F4E4, 0x1F573, 0x1F323, 0x1F324, 0x1F325, 0x1F326, 0x2601, 0x1F328, 0x1F327, 0x1F329, 0x1F32A, 0x1F32C, 0x1F32B,
    0x1F31C, 0x1F321, 0x1F6CB, 0x1F6CF, 0x1F37D, 0x1F378, 0x1F6CE, 0x1F6CD, 0x24C5, 0x267F, 0x1F6C6, 0x1F588, 0x1F393, 0x1F5E4, 0x1F5E5, 0x1F5E6,
    0x1F5E7, 0x1F6EA, 0x1F43F, 0x1F426, 0x1F41F, 0x1F415, 0x1F408, 0x1F66C, 0x1F66E, 0x1F66D, 0x1F66F, 0x1F5FA, 0x1F30D, 0x1F30F, 0x1F30E, 0x1F54A,
];

const SYMBOL: [u32; 224] = [
    0x20, 0x21, 0x2200, 0x23, 0x2203, 0x25, 0x26, 0x220B, 0x28, 0x29, 0, 0x2B, 0x2C, 0x2212, 0x2E, 0x2F,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F,
    0x2245, 0x391, 0x392, 0x3A7, 0x394, 0x395, 0x3A6, 0x393, 0x397, 0x399, 0x3D1, 0x39A, 0x39B, 0x39C, 0x39D, 0x39F,
    0x3A0, 0x398, 0x3A1, 0x3A3, 0x3A4, 0x3A5, 0x3C2, 0x3A9, 0x39E, 0x3A8, 0x396, 0x5B, 0x2234, 0x5D, 0x22A5, 0x5F,
    0, 0x3B1, 0x3B2, 0x3C7, 0x3B4, 0x3B5, 0x3C6, 0x3B3, 0x3B7, 0x3B9, 0x3D5, 0x3BA, 0x3BB, 0x3BC, 0x3BD, 0x3BF,
    0x3C0, 0x3B8, 0x3C1, 0x3C3, 0x3C4, 0x3C5, 0x3D6, 0x3C9, 0x3BE, 0x3C8, 0x3B6, 0x7B, 0x7C, 0x7D, 0x223C, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0x20AC, 0x3D2, 0x2032, 0x2264, 0x2044, 0x221E, 0x192, 0x2663, 0x2666, 0x2665, 0x2660, 0x2194, 0x2190, 0x2191, 0x2192, 0x2193,
    0xB0, 0xB1, 0x2033, 0x2265, 0xD7, 0x221D, 0x2202, 0x2022, 0xF7, 0x2260, 0x2261, 0x2248, 0x2026, 0x23D0, 0x23AF, 0x21B5,
    0x2135, 0x2111, 0x211C, 0x2118, 0x2297, 0x2295, 0x2205, 0x2229, 0x222A, 0x2283, 0x2287, 0x2284, 0x2282, 0x2286, 0x2208, 0x2209,
    0x2220, 0x2207, 0xAE, 0xA9, 0x2122, 0x220F, 0x221A, 0x22C5, 0xAC, 0x2227, 0x2228, 0x21D4, 0x21D0, 0x21D1, 0x21D2, 0x21D3,
    0x25CA, 0x2329, 0xAE, 0xA9, 0x2122, 0x2211, 0x239B, 0x239C, 0x239D, 0x23A1, 0x23A2, 0x23A3, 0x23A7, 0x23A8, 0x23A9, 0x23AA,
    0, 0x232A, 0x222B, 0x2320, 0, 0x2321, 0x239E, 0x239F, 0x23A0, 0x23A4, 0x23A5, 0x23A6, 0x23AB, 0x23AC, 0x23AD, 0,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        ComposeInput, Composer, EditMap, FontDataSource, FontOrigin, FontSource,
        GlyphPresentation, Outcome, Query, Work,
    };
    use crate::fonts::{MemoryFontSource, describe_font, face_covers_sequence, load_font_data};
    use harfrust::{Font, GlyphId};
    use layer_core::authored::text::{
        CharStyle, DigitStyle, Frame, ParagraphStyle, StandIn, Story, Tag4, TextCase,
        WritingMode,
    };
    use read_fonts::model::{Blob, Source};
    use std::sync::Arc;

    fn unpack_library_font(id: &str) -> Vec<u8> {
        let lib = font_library::library();
        let face = &lib.font(id).expect("bundled font").faces[0];
        let packed = face.packed.as_ref().expect("packed font");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/fonts/library")
            .join(&packed.file);
        lib.unpack(&std::fs::read(&path).unwrap()).unwrap()
    }

    fn library_source(ids: &[&str]) -> MemoryFontSource {
        let lib = font_library::library();
        let mut src = MemoryFontSource::new();
        for &id in ids {
            let font = lib.font(id).expect("bundled font");
            for face in &font.faces {
                let Some(packed) = &face.packed else { continue };
                let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../assets/fonts/library")
                    .join(&packed.file);
                let bytes: Arc<[u8]> = Arc::from(lib.unpack(&std::fs::read(&path).unwrap()).unwrap());
                src.add_font_bytes(bytes, 0, Some(id), FontOrigin::Library, id == "arimo");
            }
        }
        src
    }

    fn build_symbol_cmap_font(base_ttf: &[u8], family: &str, postscript: &str) -> Arc<[u8]> {
        let base_font = Font::new(Source::Blob(Blob::Shared(Arc::new(base_ttf.to_vec()))), 0).unwrap();
        let base_cmap = base_font.charmap();
        let space_gid = base_cmap.map_unicode(' ').map_or(1u16, |g| g.to_u32() as u16);
        let fallback_gid = base_cmap.map_unicode('A').map_or(2u16, |g| g.to_u32() as u16);

        let mut cmap = Vec::with_capacity(492);
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&3u16.to_be_bytes());
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&12u32.to_be_bytes());
        cmap.extend_from_slice(&4u16.to_be_bytes());
        cmap.extend_from_slice(&480u16.to_be_bytes());
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&4u16.to_be_bytes());
        cmap.extend_from_slice(&4u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&0xF0FFu16.to_be_bytes());
        cmap.extend_from_slice(&0xFFFFu16.to_be_bytes());
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&0xF020u16.to_be_bytes());
        cmap.extend_from_slice(&0xFFFFu16.to_be_bytes());
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&4u16.to_be_bytes());
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&space_gid.to_be_bytes());
        for code in 0x21u32..=0xFFu32 {
            let gid = char::from_u32(code)
                .and_then(|ch| base_cmap.map_unicode(ch))
                .filter(|&g| g != GlyphId::NOTDEF && (0x21..=0x7E).contains(&code))
                .map_or(fallback_gid, |g| g.to_u32() as u16);
            cmap.extend_from_slice(&gid.to_be_bytes());
        }

        let records = [(1u16, family), (2, "Regular"), (4, family), (6, postscript)];
        let mut strings = Vec::new();
        let mut name = Vec::new();
        name.extend_from_slice(&0u16.to_be_bytes());
        name.extend_from_slice(&(records.len() as u16).to_be_bytes());
        name.extend_from_slice(&((6 + records.len() * 12) as u16).to_be_bytes());
        for (id, text) in records {
            let off = strings.len() as u16;
            for unit in text.encode_utf16() {
                strings.extend_from_slice(&unit.to_be_bytes());
            }
            let len = strings.len() as u16 - off;
            name.extend_from_slice(&3u16.to_be_bytes());
            name.extend_from_slice(&1u16.to_be_bytes());
            name.extend_from_slice(&0x0409u16.to_be_bytes());
            name.extend_from_slice(&id.to_be_bytes());
            name.extend_from_slice(&len.to_be_bytes());
            name.extend_from_slice(&off.to_be_bytes());
        }
        name.extend_from_slice(&strings);

        let num_tables = u16::from_be_bytes([base_ttf[4], base_ttf[5]]) as usize;
        let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(num_tables);
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            let tag: [u8; 4] = base_ttf[rec..rec + 4].try_into().unwrap();
            let off = u32::from_be_bytes(base_ttf[rec + 8..rec + 12].try_into().unwrap()) as usize;
            let len = u32::from_be_bytes(base_ttf[rec + 12..rec + 16].try_into().unwrap()) as usize;
            let data = match &tag {
                b"cmap" => cmap.clone(),
                b"name" => name.clone(),
                b"head" => {
                    let mut h = base_ttf[off..off + len].to_vec();
                    h[8..12].copy_from_slice(&0u32.to_be_bytes());
                    h
                }
                _ => base_ttf[off..off + len].to_vec(),
            };
            tables.push((tag, data));
        }
        tables.sort_by_key(|(tag, _)| *tag);

        let n = tables.len() as u16;
        let entry_sel = (15 - n.leading_zeros()) as u16;
        let search_range = (1u16 << entry_sel) * 16;
        let range_shift = n * 16 - search_range;
        let mut out = Vec::new();
        out.extend_from_slice(&base_ttf[0..4]);
        out.extend_from_slice(&n.to_be_bytes());
        out.extend_from_slice(&search_range.to_be_bytes());
        out.extend_from_slice(&entry_sel.to_be_bytes());
        out.extend_from_slice(&range_shift.to_be_bytes());

        let checksum = |buf: &[u8]| -> u32 {
            let mut sum = 0u32;
            for chunk in buf.chunks(4) {
                let mut b = [0u8; 4];
                b[..chunk.len()].copy_from_slice(chunk);
                sum = sum.wrapping_add(u32::from_be_bytes(b));
            }
            sum
        };

        let mut data_off = 12 + tables.len() * 16;
        let mut head_off = 0usize;
        for (tag, data) in &tables {
            if tag == b"head" {
                head_off = data_off;
            }
            out.extend_from_slice(tag);
            out.extend_from_slice(&checksum(data).to_be_bytes());
            out.extend_from_slice(&(data_off as u32).to_be_bytes());
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            data_off += (data.len() + 3) & !3;
        }
        for (_, data) in &tables {
            out.extend_from_slice(data);
            while out.len() % 4 != 0 {
                out.push(0);
            }
        }
        let adj = 0xB1B0AFBAu32.wrapping_sub(checksum(&out));
        out[head_off + 8..head_off + 12].copy_from_slice(&adj.to_be_bytes());
        Arc::from(out)
    }

    #[test]
    fn symbol_encoding_matches_legacy_names_and_covers_all_entries_in_library() {
        assert_eq!(SymbolEncoding::for_font("Wingdings"), Some(SymbolEncoding::Wingdings));
        assert_eq!(SymbolEncoding::for_font("Wingdings-Regular"), Some(SymbolEncoding::Wingdings));
        assert_eq!(SymbolEncoding::for_font("Wingdings 2"), Some(SymbolEncoding::Wingdings2));
        assert_eq!(SymbolEncoding::for_font("Wingdings2"), Some(SymbolEncoding::Wingdings2));
        assert_eq!(SymbolEncoding::for_font("Wingdings 3"), Some(SymbolEncoding::Wingdings3));
        assert_eq!(SymbolEncoding::for_font("Wingdings3"), Some(SymbolEncoding::Wingdings3));
        assert_eq!(SymbolEncoding::for_font("Webdings"), Some(SymbolEncoding::Webdings));
        assert_eq!(SymbolEncoding::for_font("Symbol"), Some(SymbolEncoding::Symbol));
        assert_eq!(SymbolEncoding::for_font("SymbolMT"), Some(SymbolEncoding::Symbol));
        for unrelated in ["Noto Sans Symbols 2", "Segoe UI Symbol", "Apple Symbols", "Arimo"] {
            assert_eq!(SymbolEncoding::for_font(unrelated), None, "{unrelated}");
        }

        assert_eq!(SymbolEncoding::Wingdings.map_char('A'), '\u{270C}');
        assert_eq!(SymbolEncoding::Wingdings.map_char('\u{F041}'), '\u{270C}');
        assert_eq!(SymbolEncoding::Wingdings2.map_char('P'), '\u{1F5F8}');
        assert_eq!(SymbolEncoding::Wingdings2.map_char('\u{F052}'), '\u{2611}');
        assert_eq!(SymbolEncoding::Wingdings3.map_char('D'), '\u{2B80}');
        assert_eq!(SymbolEncoding::Webdings.map_char('a'), '\u{2714}');
        assert_eq!(SymbolEncoding::Symbol.map_char('a'), '\u{03B1}');
        assert_eq!(SymbolEncoding::Symbol.map_char('\u{F061}'), '\u{03B1}');
        assert_eq!(SymbolEncoding::Symbol.map_char('\n'), '\n');
        assert_eq!(SymbolEncoding::Symbol.map_char('*'), '*');

        let lib = font_library::library();
        let all_encodings = [
            (SymbolEncoding::Wingdings, 222usize),
            (SymbolEncoding::Wingdings2, 216),
            (SymbolEncoding::Wingdings3, 208),
            (SymbolEncoding::Webdings, 222),
            (SymbolEncoding::Symbol, 186),
        ];
        let mut total = 0usize;
        for (enc, expected_count) in all_encodings {
            let mut count = 0usize;
            for (idx, &code) in enc.table().iter().enumerate() {
                if code == 0 {
                    continue;
                }
                count += 1;
                let ch = char::from_u32(code).expect("valid Unicode scalar");
                let covered = lib.fonts.iter().flat_map(|f| &f.faces).any(|face| lib.letters(face).contains(ch));
                assert!(covered, "{enc:?} byte 0x{:02X} -> U+{code:04X} must be drawn by a library font", idx + 0x20);
            }
            assert_eq!(count, expected_count, "{enc:?}");
            total += count;
        }
        assert_eq!(total, 1054);
    }

    #[test]
    fn symbol_display_maps_without_device_font_uses_symbol_cmap_with_device_font_and_skips_case() {
        let without_device = library_source(&["arimo", "tinos", "noto-sans-symbols-2", "noto-color-emoji"]);
        let arimo_ttf = unpack_library_font("arimo");
        let device_wingdings = build_symbol_cmap_font(&arimo_ttf, "Wingdings", "Wingdings-Regular");

        let cand = describe_font(Arc::clone(&device_wingdings), 0, None, None, FontOrigin::Device).unwrap();
        assert_eq!(cand.descriptor.families.first().map(AsRef::as_ref), Some("Wingdings"));
        assert_eq!(cand.descriptor.postscript.as_deref(), Some("Wingdings-Regular"));
        let loaded = load_font_data(
            crate::api::FaceKey(99),
            FontDataSource::WholeFile {
                bytes: Arc::clone(&device_wingdings),
                face_index: 0,
                digest: None,
                digest_checked: false,
            },
            &cand,
        )
        .unwrap();
        assert!(loaded.font.charmap().unicode_is_symbol());
        let mut scratch = Vec::new();
        for seq in ["A", "Q", "\u{F041}", " ", "\u{F020}", "a", "\u{F061}"] {
            assert!(
                face_covers_sequence(&loaded, seq, GlyphPresentation::Text, &mut scratch),
                "3,0 symbol cmap must cover {seq:?}"
            );
        }

        let mut with_device = without_device.clone();
        with_device.add_font_bytes(Arc::clone(&device_wingdings), 0, None, FontOrigin::Device, false);

        let wingdings_desc = FontDescriptor {
            postscript: Some("Wingdings-Regular".into()),
            ..FontDescriptor::new(vec!["Wingdings".into()])
        };
        let raw = "AQ\u{F041}\u{0081}C";
        let style = CharStyle { size: Some(32.0), ..CharStyle::new(0) };
        let mut story =
            Story::plain(raw, wingdings_desc.clone(), style.clone(), ParagraphStyle::default(), WritingMode::HorizontalTb)
                .unwrap();
        story.spans = [layer_core::authored::text::Span {
            mark: 1,
            range: layer_core::authored::text::TextRange::new(0, 2),
            body: layer_core::authored::text::SpanBody::Pair(layer_core::authored::text::PairSpan {
                seam: 1,
                kern: Some(layer_core::authored::text::Length::em(-0.04)),
            }),
        }]
        .into();
        story.next_mark = Some(2);
        let story = Arc::new(story);
        let frame = Arc::new(Frame::point());

        let mut composer = Composer::new();
        let Outcome::Ready(prop_no_dev) = composer.compose(
            &ComposeInput::new(Arc::clone(&story), Arc::clone(&frame)),
            &without_device,
            &mut Work::default(),
        ) else {
            panic!("expected ready without device font");
        };
        let catalogs: Vec<Option<&str>> = prop_no_dev
            .result
            .faces
            .iter()
            .map(|f| f.descriptor.catalog.as_deref())
            .collect();
        assert!(catalogs.contains(&Some("noto-sans-symbols-2")), "{catalogs:?}");
        assert!(catalogs.contains(&Some("noto-color-emoji")), "{catalogs:?}");
        assert!(!catalogs.contains(&Some("arimo")), "{catalogs:?}");
        assert_eq!(prop_no_dev.result.clusters.len(), 5);

        let edit_map = EditMap::from_result(&story, &prop_no_dev.result);
        assert_eq!(edit_map.grapheme_boundaries, vec![0, 1, 2, 5, 7, 8]);
        let mut pos = crate::api::CaretPos::downstream(0);
        let mut visited = vec![pos.offset];
        for _ in 0..5 {
            pos = edit_map.move_letter(pos, crate::api::MoveDirection::Right);
            visited.push(pos.offset);
        }
        assert_eq!(visited, vec![0, 1, 2, 5, 7, 8]);
        let sel = edit_map.selection_shapes(0, raw.len() as u64);
        assert!(!sel.is_empty());

        let Outcome::Ready(prop_dev) = composer.compose(
            &ComposeInput::new(Arc::clone(&story), Arc::clone(&frame)),
            &with_device,
            &mut Work::default(),
        ) else {
            panic!("expected ready with device font");
        };
        assert_eq!(prop_dev.result.faces.len(), 1, "{:?}", prop_dev.result.faces);
        assert_eq!(prop_dev.result.faces[0].descriptor.families[0].as_ref(), "Wingdings");
        assert_eq!(prop_dev.result.clusters.len(), 5);
        assert!(
            ((prop_dev.result.clusters[0].advance[0] + 0.04 * 32.0) - prop_dev.result.clusters[2].advance[0]).abs() < 1e-6,
            "'A' (with -0.04em kern) and U+F041 must shape to the same glyph through the 3,0 cmap: {:?} vs {:?}",
            prop_dev.result.clusters[0].advance,
            prop_dev.result.clusters[2].advance,
        );
        assert!(prop_dev.result.clusters[3].advance[0] > 0.0, "C1 code 0x81 must shape visibly through the 3,0 cmap");
        assert_eq!(EditMap::from_result(&story, &prop_dev.result).grapheme_boundaries, vec![0, 1, 2, 5, 7, 8]);

        for case in [TextCase::Uppercase, TextCase::Lowercase, TextCase::Capitalize, TextCase::SmallCaps] {
            let mut cased_style = CharStyle {
                size: Some(32.0),
                case: Some(case),
                digits: Some(DigitStyle::Arabic),
                ..CharStyle::new(0)
            };
            let plain_story = Arc::new(
                Story::plain(
                    "aA0",
                    wingdings_desc.clone(),
                    CharStyle { size: Some(32.0), ..CharStyle::new(0) },
                    ParagraphStyle::default(),
                    WritingMode::HorizontalTb,
                )
                .unwrap(),
            );
            let cased_story = Arc::new(
                Story::plain(
                    "aA0",
                    wingdings_desc.clone(),
                    cased_style.clone(),
                    ParagraphStyle::default(),
                    WritingMode::HorizontalTb,
                )
                .unwrap(),
            );
            let Outcome::Ready(p0) = composer.compose(
                &ComposeInput::new(Arc::clone(&plain_story), Arc::clone(&frame)),
                &without_device,
                &mut Work::default(),
            ) else {
                panic!("plain failed");
            };
            let Outcome::Ready(p1) = composer.compose(
                &ComposeInput::new(Arc::clone(&cased_story), Arc::clone(&frame)),
                &without_device,
                &mut Work::default(),
            ) else {
                panic!("cased failed");
            };
            assert_eq!(p0.result.playback.outlines, p1.result.playback.outlines, "{case:?} without device");

            let Outcome::Ready(d0) = composer.compose(
                &ComposeInput::new(plain_story, Arc::clone(&frame)),
                &with_device,
                &mut Work::default(),
            ) else {
                panic!("plain device failed");
            };
            let Outcome::Ready(d1) = composer.compose(
                &ComposeInput::new(cased_story, Arc::clone(&frame)),
                &with_device,
                &mut Work::default(),
            ) else {
                panic!("cased device failed");
            };
            assert_eq!(d0.result.playback.outlines, d1.result.playback.outlines, "{case:?} with device");

            cased_style.stand_in = Some(Box::new(StandIn {
                face: 1,
                size_ratio: 1.0,
                width_ratio: 1.0,
                axes: [].into(),
                features: [].into(),
                synthesis: 0,
                language: None,
                case: Some(case),
            }));
            let sym2 = without_device
                .candidates(&Query {
                    descriptor: FontDescriptor { catalog: Some("noto-sans-symbols-2".into()), ..FontDescriptor::default() },
                    axes: Vec::new(),
                    language: "und".into(),
                    script: Tag4(*b"Zyyy"),
                    sequence: String::new(),
                    presentation: GlyphPresentation::Text,
                    allow_fallback: false,
                    require_verified: false,
                })
                .entries[0]
                .descriptor
                .clone();
            let si_story = Arc::new(Story {
                text: "aA0".into(),
                fonts: [wingdings_desc.clone(), sym2].into(),
                chars: [cased_style].into(),
                paragraphs: [ParagraphStyle::default()].into(),
                runs: [(3, 0)].into(),
                para_rows: [(0, 0)].into(),
                spans: [].into(),
                writing: Some(WritingMode::HorizontalTb),
                next_mark: None,
            });
            let Outcome::Ready(s1) = composer.compose(
                &ComposeInput::new(si_story, Arc::clone(&frame)),
                &without_device,
                &mut Work::default(),
            ) else {
                panic!("stand-in cased failed");
            };
            assert_eq!(p0.result.playback.outlines, s1.result.playback.outlines, "{case:?} stand-in");
        }
    }
}
