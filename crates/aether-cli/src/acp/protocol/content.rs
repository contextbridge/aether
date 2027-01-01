use agent_client_protocol::v2::schema as acp;
use foxfire_acp::content::map_content_blocks_to_text;
use llm::ContentBlock as LlmContentBlock;
use std::slice;

pub(crate) fn map_acp_to_content_blocks(blocks: Vec<acp::ContentBlock>) -> Vec<LlmContentBlock> {
    blocks
        .into_iter()
        .map(|block| match block {
            acp::ContentBlock::Text(text) => LlmContentBlock::text(text.text),
            acp::ContentBlock::Image(image) => {
                LlmContentBlock::Image { data: image.data, mime_type: image.mime_type.to_string() }
            }
            acp::ContentBlock::Audio(audio) => {
                LlmContentBlock::Audio { data: audio.data, mime_type: audio.mime_type.to_string() }
            }
            block => LlmContentBlock::text(map_content_blocks_to_text(slice::from_ref(&block))),
        })
        .collect()
}

pub(crate) fn map_user_content_block(block: &LlmContentBlock) -> acp::ContentBlock {
    match block {
        LlmContentBlock::Text { text } => acp::ContentBlock::from(text.clone()),
        LlmContentBlock::Image { data, mime_type } => {
            acp::ContentBlock::Image(acp::ImageContent::new(data.clone(), mime_type.clone()))
        }
        LlmContentBlock::Audio { data, mime_type } => {
            acp::ContentBlock::Audio(acp::AudioContent::new(data.clone(), mime_type.clone()))
        }
    }
}
