use anyhow::Result;

use crate::lang::english_name;

/// A term the translator must render a fixed way.
#[derive(Debug, Clone, PartialEq)]
pub struct GlossaryEntry {
    pub source: String,
    pub target: String,
}

/// An earlier sentence and its translation, given to the translator as context.
#[derive(Debug, Clone)]
pub struct Exchange {
    pub source: String,
    pub target: String,
}

pub struct TranslateRequest<'a> {
    pub text: &'a str,
    /// ISO 639-1 code, when known.
    pub source_language: Option<&'a str>,
    pub target_language: &'a str,
    /// Preceding sentences, oldest first.
    pub context: &'a [Exchange],
    pub glossary: &'a [GlossaryEntry],
}

/// Text-to-text translation engine. One instance serves one pipeline and is
/// called from a single worker thread.
pub trait Translator: Send {
    /// Returns the finished translation. Engines that generate incrementally
    /// call `on_delta` with the translation so far each time it grows.
    fn translate(
        &mut self,
        req: &TranslateRequest<'_>,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

/// Renders a request as a chat for instruction-following LLMs, so every LLM
/// engine prompts the same way. Context sentences become earlier turns of the
/// conversation, which keeps terminology and tone consistent.
pub fn chat_prompt(req: &TranslateRequest<'_>) -> Vec<ChatMessage> {
    let target = english_name(req.target_language);
    let source = req
        .source_language
        .map(english_name)
        .unwrap_or("foreign-language");

    let mut system = format!(
        "You are a live subtitle translator. Each user message is one line of {source} speech \
         from a video, produced by speech recognition. Reply with its natural {target} \
         translation and nothing else: no notes, no quotation marks, no romanization. \
         The line may contain recognition errors; translate the meaning the speaker intended. \
         Keep product names, model names and code identifiers in their original form."
    );
    let text_lower = req.text.to_lowercase();
    let terms: Vec<&GlossaryEntry> = req
        .glossary
        .iter()
        .filter(|g| text_lower.contains(&g.source.to_lowercase()))
        .collect();
    if !terms.is_empty() {
        system.push_str("\nUse these translations for the following terms:");
        for term in terms {
            system.push_str(&format!("\n- {} => {}", term.source, term.target));
        }
    }

    let mut messages = vec![ChatMessage {
        role: Role::System,
        content: system,
    }];
    for exchange in req.context {
        messages.push(ChatMessage {
            role: Role::User,
            content: exchange.source.clone(),
        });
        messages.push(ChatMessage {
            role: Role::Assistant,
            content: exchange.target.clone(),
        });
    }
    messages.push(ChatMessage {
        role: Role::User,
        content: req.text.to_string(),
    });
    messages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_carries_context_and_only_relevant_glossary() {
        let glossary = [
            GlossaryEntry {
                source: "Quantization".into(),
                target: "양자화".into(),
            },
            GlossaryEntry {
                source: "fine-tuning".into(),
                target: "파인튜닝".into(),
            },
        ];
        let context = [Exchange {
            source: "Hello.".into(),
            target: "안녕하세요.".into(),
        }];
        let req = TranslateRequest {
            text: "Let's talk about quantization.",
            source_language: Some("en"),
            target_language: "ko",
            context: &context,
            glossary: &glossary,
        };
        let messages = chat_prompt(&req);

        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].role, Role::System);
        assert!(messages[0].content.contains("English"));
        assert!(messages[0].content.contains("Korean"));
        assert!(messages[0].content.contains("Quantization => 양자화"));
        assert!(!messages[0].content.contains("파인튜닝"));
        assert_eq!(messages[1].content, "Hello.");
        assert_eq!(messages[2].role, Role::Assistant);
        assert_eq!(messages[3].content, "Let's talk about quantization.");
    }
}
