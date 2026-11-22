const PICTURE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "avif", "bmp", "tiff", "ico", "heic", "heif",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    pub src: String,
    pub link: Option<String>,
    pub alt: String,
}

struct ImageLine<'a> {
    bang: bool,
    bracket: &'a str,
    paren: &'a str,
}

fn image_line(line: &str) -> Option<ImageLine<'_>> {
    let t = line.trim();
    let (bang, rest) = match t.strip_prefix('!') {
        Some(rest) => (true, rest),
        None => (false, t),
    };
    let inner = rest.strip_prefix('[')?;
    let close = inner.find("](")?;
    let bracket = &inner[..close];
    let paren = inner[close + 2..].strip_suffix(')')?;
    if bracket.contains(['[', ']']) || paren.contains(')') {
        return None;
    }
    Some(ImageLine { bang, bracket: bracket.trim(), paren: paren.trim() })
}

pub fn is_image_line(line: &str) -> bool {
    image_ref(line, |_| false).is_some()
}

pub fn is_url(name: &str) -> bool {
    name.starts_with("http://") || name.starts_with("https://")
}

pub fn names_picture_file(name: &str) -> bool {
    let path = name.split(['?', '#']).next().unwrap_or(name);
    let ext = path.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
    name.ends_with("?svg") || ext.is_some_and(|ext| PICTURE_EXTENSIONS.contains(&ext.as_str()))
}

pub fn image_ref(line: &str, resolves: impl Fn(&str) -> bool) -> Option<ImageRef> {
    let ImageLine { bang, bracket, paren } = image_line(line)?;
    let owned = |s: &str| s.to_string();
    if !bang {
        let picture = bracket.is_empty() && names_picture_file(paren);
        return picture.then(|| ImageRef { src: owned(paren), link: None, alt: String::new() });
    }
    match (bracket.is_empty(), paren.is_empty()) {
        (true, true) => None,
        (false, true) => Some(ImageRef { src: owned(bracket), link: None, alt: owned(bracket) }),
        (true, false) => Some(ImageRef { src: owned(paren), link: None, alt: String::new() }),
        (false, false) if is_url(bracket) || resolves(bracket) => {
            Some(ImageRef { src: owned(bracket), link: Some(owned(paren)), alt: owned(bracket) })
        }
        (false, false) => Some(ImageRef { src: owned(paren), link: None, alt: owned(bracket) }),
    }
}
