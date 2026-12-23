//! Text files from other programs.

/// What a text file says. Notepad's *Unicode* and Windows PowerShell's `>` write UTF-16, which
/// read as UTF-8 has a zero after every letter, and no links.
pub fn decode(bytes: &[u8]) -> String {
    let wide = |b: &[u8], of: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b.as_chunks::<2>().0.iter().map(|c| of(*c)).collect::<Vec<_>>());
    match bytes {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_list_holds_its_links_whatever_program_saved_it() {
        let list = "https://a.example/1.zip\r\nhttps://b.example/ü.zip\r\n";
        let le: Vec<u8> = [0xff, 0xfe].into_iter().chain(list.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let be: Vec<u8> = [0xfe, 0xff].into_iter().chain(list.encode_utf16().flat_map(u16::to_be_bytes)).collect();
        let marked: Vec<u8> = [0xef, 0xbb, 0xbf].into_iter().chain(list.bytes()).collect();
        for bytes in [le, be, marked, list.as_bytes().to_vec()] {
            assert_eq!(super::decode(&bytes), list);
            assert_eq!(crate::grabber::parse_url_list(&super::decode(&bytes)).len(), 2);
        }
    }
}
