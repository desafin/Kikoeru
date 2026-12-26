/// English name of a language code, for prompts. Unknown codes are returned as-is,
/// which LLMs generally still understand.
pub fn english_name(code: &str) -> &str {
    match code {
        "en" => "English",
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "ru" => "Russian",
        other => other,
    }
}
