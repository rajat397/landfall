//! Voice input: package captured PCM and turn a model reply into a transcript.
//!
//! Pure helpers only. The microphone lives in the platform layer and the HTTP
//! call in the binary; this module is what can be tested without either.

use serde_json::{json, Value};

/// Wrap 16-bit PCM in a minimal WAV container (PCM, mono or interleaved).
pub fn wav(samples: &[i16], sample_rate: u32, channels: u8) -> Vec<u8> {
    let channels = channels.max(1);
    let data_len = (samples.len() * 2) as u32;
    let byte_rate = sample_rate * u32::from(channels) * 2;
    let block_align = u16::from(channels) * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&u16::from(channels).to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Gemini `generateContent` body asking for a transcript of base64 WAV audio.
pub fn transcription_body(wav_base64: &str) -> String {
    json!({
        "contents": [{
            "role": "user",
            "parts": [
                {"text": "Transcribe the speech in this audio. Reply with the transcript only, no commentary."},
                {"inlineData": {"mimeType": "audio/wav", "data": wav_base64}},
            ],
        }],
        "generationConfig": {"temperature": 0},
    })
    .to_string()
}

/// Pull the transcript out of a Gemini reply. Empty or missing text is an error.
pub fn parse_transcription(body: &str) -> Result<String, String> {
    let response: Value =
        serde_json::from_str(body).map_err(|e| format!("response is not JSON: {e}"))?;
    let parts = response["candidates"][0]["content"]["parts"]
        .as_array()
        .ok_or_else(|| "response has no candidates".to_string())?;
    let text: String = parts.iter().filter_map(|part| part["text"].as_str()).collect();
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("empty transcript".to_string());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_well_formed() {
        let bytes = wav(&[1, -1, 0], 16000, 1);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 16000);
        assert_eq!(bytes.len(), 44 + 3 * 2);
        let data_len = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
        assert_eq!(data_len, 6);
        // the samples are little-endian i16 after the header
        assert_eq!(i16::from_le_bytes(bytes[44..46].try_into().unwrap()), 1);
        assert_eq!(i16::from_le_bytes(bytes[46..48].try_into().unwrap()), -1);
    }

    #[test]
    fn transcription_body_carries_the_audio() {
        let body = transcription_body("QUJD");
        let value: Value = serde_json::from_str(&body).unwrap();
        let parts = value["contents"][0]["parts"].as_array().unwrap();
        assert_eq!(parts[1]["inlineData"]["mimeType"], "audio/wav");
        assert_eq!(parts[1]["inlineData"]["data"], "QUJD");
    }

    #[test]
    fn transcription_is_parsed_and_trimmed() {
        let body = json!({"candidates":[{"content":{"parts":[{"text":"  hello there \n"}]}}]}).to_string();
        assert_eq!(parse_transcription(&body).unwrap(), "hello there");
        assert!(parse_transcription("{}").is_err());
        let empty = json!({"candidates":[{"content":{"parts":[{"text":"   "}]}}]}).to_string();
        assert!(parse_transcription(&empty).is_err());
    }
}
