//! System prompts for LLM-backed payload generation. Each kind returns a
//! system prompt that constrains the model to emit only the raw file content
//! (no Markdown fences, no commentary) and the conventional file extension.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    BadUsb,
    EvilPortal,
    SubGhz,
    Infrared,
    Nfc,
}

impl Kind {
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        Ok(match s.to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
            "badusb" | "bad_usb" | "duckyscript" => Kind::BadUsb,
            "evil_portal" | "evilportal" | "portal" | "html" => Kind::EvilPortal,
            "subghz" | "sub_ghz" | "sub" => Kind::SubGhz,
            "infrared" | "ir" => Kind::Infrared,
            "nfc" => Kind::Nfc,
            other => anyhow::bail!(
                "unknown generate kind '{other}' (badusb|evil_portal|subghz|infrared|nfc)"
            ),
        })
    }

    pub fn extension(self) -> &'static str {
        match self {
            Kind::BadUsb => "txt",
            Kind::EvilPortal => "html",
            Kind::SubGhz => "sub",
            Kind::Infrared => "ir",
            Kind::Nfc => "nfc",
        }
    }

    pub fn system_prompt(self) -> &'static str {
        match self {
            Kind::BadUsb => {
                "You write Flipper Zero BadUSB DuckyScript. Output ONLY the raw \
                 DuckyScript, with no Markdown fences and no explanation. Use \
                 valid commands (STRING, DELAY, GUI, ENTER, etc.) and a DELAY \
                 after any window/app switch. Do not include a REM line unless it \
                 adds necessary context."
            }
            Kind::EvilPortal => {
                "You write a single self-contained captive-portal HTML page for a \
                 Flipper/Marauder evil portal. Output ONLY the raw HTML document, \
                 no Markdown fences, no explanation. Inline all CSS. The form must \
                 POST to \"/get\" so Marauder captures the fields."
            }
            Kind::SubGhz => {
                "You write Flipper Zero Sub-GHz .sub capture files. Output ONLY the \
                 raw file content (Filetype, Version, Frequency, Preset, Protocol \
                 and the data lines), no Markdown fences, no explanation. If you are \
                 unsure of exact timing data, say so in a single REM-style comment \
                 rather than inventing values."
            }
            Kind::Infrared => {
                "You write Flipper Zero Infrared .ir files. Output ONLY the raw file \
                 content (Filetype: IR signals file, Version, then name/type/protocol/ \
                 address/command blocks), no Markdown fences, no explanation."
            }
            Kind::Nfc => {
                "You write Flipper Zero NFC .nfc files. Output ONLY the raw file \
                 content (Filetype, Version, Device type, UID and data blocks), no \
                 Markdown fences, no explanation."
            }
        }
    }
}

/// Strip accidental Markdown fences if the model added them anyway.
pub fn strip_fences(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        // Drop the opening fence's language tag line and the closing fence.
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or("");
        let body = body.strip_suffix("```").unwrap_or(body);
        return body.trim().to_string();
    }
    trimmed.to_string()
}
