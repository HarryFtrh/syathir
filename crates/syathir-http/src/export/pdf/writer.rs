use super::*;

pub(super) fn assemble_pdf_1_4(
    title: &str,
    page_w: f32,
    page_h: f32,
    page_streams: &[String],
    images: &[PdfEmbeddedImage],
) -> Vec<u8> {
    // Object layout:
    // 1: Catalog
    // 2: Pages
    // 3: Font F1 (Helvetica)
    // 4: Font F2 (Helvetica-Bold)
    // 5: Info dictionary
    // 6 + 2*i: Page object i
    // 7 + 2*i: Content stream object i
    // After pages: XObject Image objects (+ optional SMask objects)
    let page_count = page_streams.len();
    let first_img_obj = 6 + page_count * 2;

    // Pre-assign object numbers for images and optional alpha SMasks.
    let mut next_obj = first_img_obj;
    let mut img_obj_nums: Vec<(usize, Option<usize>)> = Vec::with_capacity(images.len());
    for img in images {
        let im_num = next_obj;
        next_obj += 1;
        let smask_num = match &img.payload {
            PdfImagePayload::RgbFlate {
                compressed_alpha: Some(_),
                ..
            } => {
                let s = next_obj;
                next_obj += 1;
                Some(s)
            }
            _ => None,
        };
        img_obj_nums.push((im_num, smask_num));
    }

    let xobject_res = if img_obj_nums.is_empty() {
        String::new()
    } else {
        let entries: Vec<String> = img_obj_nums
            .iter()
            .enumerate()
            .map(|(idx, (obj_num, _))| format!("/Im{idx} {obj_num} 0 R"))
            .collect();
        format!(" /XObject << {} >>", entries.join(" "))
    };

    let mut objects: Vec<Vec<u8>> = Vec::with_capacity(next_obj.saturating_sub(1));

    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());

    let kids: Vec<String> = (0..page_count)
        .map(|i| format!("{} 0 R", 6 + i * 2))
        .collect();
    objects.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            page_count
        )
        .into_bytes(),
    );

    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    objects.push(
        format!(
            "<< /Title ({}) /Producer (Syathir PDF 1.4) >>",
            escape_pdf_string(title)
        )
        .into_bytes(),
    );

    for (i, stream) in page_streams.iter().enumerate() {
        let content_obj_num = 7 + i * 2;
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.2} {page_h:.2}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >>{xobject_res} >> /Contents {content_obj_num} 0 R >>"
            )
            .into_bytes(),
        );
        let stream_bytes = stream.as_bytes();
        let mut content_obj =
            format!("<< /Length {} >>\nstream\n", stream_bytes.len()).into_bytes();
        content_obj.extend_from_slice(stream_bytes);
        content_obj.extend_from_slice(b"\nendstream");
        objects.push(content_obj);
    }

    for (img, &(_, smask_num)) in images.iter().zip(img_obj_nums.iter()) {
        match &img.payload {
            PdfImagePayload::Jpeg { bytes, color_space } => {
                let mut obj = format!(
                    "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {color_space} /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
                    img.width_px,
                    img.height_px,
                    bytes.len()
                )
                .into_bytes();
                obj.extend_from_slice(bytes);
                obj.extend_from_slice(b"\nendstream");
                objects.push(obj);
            }
            PdfImagePayload::RgbFlate {
                compressed_rgb,
                compressed_alpha,
            } => {
                let smask_ref = smask_num
                    .map(|n| format!(" /SMask {n} 0 R"))
                    .unwrap_or_default();
                let mut obj = format!(
                    "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode{smask_ref} /Length {} >>\nstream\n",
                    img.width_px,
                    img.height_px,
                    compressed_rgb.len()
                )
                .into_bytes();
                obj.extend_from_slice(compressed_rgb);
                obj.extend_from_slice(b"\nendstream");
                objects.push(obj);

                if let Some(alpha_bytes) = compressed_alpha {
                    let mut mask_obj = format!(
                        "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                        img.width_px,
                        img.height_px,
                        alpha_bytes.len()
                    )
                    .into_bytes();
                    mask_obj.extend_from_slice(alpha_bytes);
                    mask_obj.extend_from_slice(b"\nendstream");
                    objects.push(mask_obj);
                }
            }
        }
    }

    let mut out = Vec::with_capacity(4096);
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut offsets: Vec<usize> = Vec::with_capacity(objects.len() + 1);
    offsets.push(0);

    for (idx, body) in objects.iter().enumerate() {
        let obj_num = idx + 1;
        offsets.push(out.len());
        out.extend_from_slice(format!("{obj_num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }

    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for &off in &offsets[1..] {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_offset
        )
        .as_bytes(),
    );
    out
}

pub(super) fn write_text_line(
    stream: &mut String,
    font: &str,
    size: f32,
    x: f32,
    y: f32,
    text: &str,
) {
    stream.push_str(&format!(
        "BT /{font} {size:.2} Tf 1 0 0 1 {x:.2} {y:.2} Tm ({}) Tj ET\n",
        escape_pdf_string(text)
    ));
}

fn escape_pdf_string(input: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\r' | '\n' | '\t' => out.push(' '),
            c if (0x20..=0x7E).contains(&(c as u32)) => out.push(c),
            '€' => out.push_str("\\200"),
            c if (0xA0..=0xFF).contains(&(c as u32)) => {
                let _ = write!(out, "\\{:03o}", c as u8);
            }
            '–' | '—' => out.push('-'),
            '“' | '”' => out.push('"'),
            '‘' | '’' => out.push('\''),
            '•' => out.push('*'),
            _ => out.push('?'),
        }
    }
    out
}

pub(super) fn wrap_text(text: &str, max_width_pt: f32, font_size: f32) -> Vec<String> {
    let char_w = (font_size * 0.54).max(1.0);
    let max_chars = ((max_width_pt / char_w).floor() as usize).max(4);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in trimmed.split_whitespace() {
        if word.chars().count() > max_chars {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            let mut chunk = String::new();
            for ch in word.chars() {
                if chunk.chars().count() >= max_chars {
                    lines.push(std::mem::take(&mut chunk));
                }
                chunk.push(ch);
            }
            if !chunk.is_empty() {
                current = chunk;
            }
            continue;
        }
        let needed = if current.is_empty() {
            word.chars().count()
        } else {
            current.chars().count() + 1 + word.chars().count()
        };
        if needed > max_chars && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

pub(super) fn clip_text(text: &str, max_width_pt: f32, font_size: f32) -> String {
    let char_w = (font_size * 0.54).max(1.0);
    let max_chars = ((max_width_pt / char_w).floor() as usize).max(3);
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text.to_string()
    } else if max_chars > 3 {
        let mut s: String = chars[..max_chars - 3].iter().collect();
        s.push_str("...");
        s
    } else {
        chars[..max_chars].iter().collect()
    }
}
