use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::{ChatGif, Emote};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyToken {
    Text(Range<usize>),
    Mention(Range<usize>),
    Url { range: Range<usize>, url: String },
    Emote(Emote),
    Gif(ChatGif),
}
