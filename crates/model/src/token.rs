use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::{ChatGif, Emote};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyToken {
    Text(Range<usize>),
    Mention(Range<usize>),
    Url { range: Range<usize>, url: String },
    Emote(Box<Emote>),
    Gif(Box<ChatGif>),
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use super::BodyToken;
    use crate::{Badge, ChatMessage, Emote, EmoteImage};

    #[test]
    fn keeps_compact_in_memory_layouts() {
        assert!(size_of::<BodyToken>() <= 48);
        assert!(size_of::<EmoteImage>() <= 64);
        assert!(size_of::<Badge>() <= 32);
        assert!(size_of::<Emote>() <= 168);
        assert!(size_of::<ChatMessage>() <= 344);
    }
}
