//! Markdown syntax models and parse/serialize helpers shared by editor blocks.

pub(crate) mod code_highlight;
pub(crate) mod footnote;
pub(crate) mod frontmatter;
pub(crate) mod html;
pub(crate) mod html_paste;
pub(crate) mod image;
pub mod inline;
pub(crate) mod link;
pub(crate) mod paste;
pub(crate) mod references;
pub(crate) mod source_highlight;
pub mod table;

pub(crate) fn is_toc_marker(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("[toc]")
}
