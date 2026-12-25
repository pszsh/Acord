#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagePart {
    Signature,
    Description,
    Heading,
    Name,
    Type,
    MemberDoc,
    Code,
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSpan {
    pub part: PagePart,
    pub text: String,
}
