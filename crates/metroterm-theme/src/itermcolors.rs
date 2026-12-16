//! Import bounded XML `.itermcolors` property lists. Only explicit terminal color
//! dictionaries are read; malformed or incomplete documents are rejected.
use crate::{ColorRgba, TerminalScheme};
use roxmltree::{Document, Node, ParsingOptions};

fn slot_of(name: &str) -> Option<usize> {
    Some(match name {
        "Background Color" => 16,
        "Foreground Color" => 17,
        "Cursor Color" => 18,
        "Cursor Text Color" => 19,
        "Selection Color" => 20,
        "Selected Text Color" => 21,
        "Inactive Selection Color" => 22,
        other => {
            let index = other.strip_prefix("Ansi ")?.strip_suffix(" Color")?;
            index.parse::<usize>().ok().filter(|i| *i < 16)?
        }
    })
}

/// Validate plist dictionary structure and return key/value pairs, ignoring comments.
fn dictionary<'a, 'input>(
    dict: Node<'a, 'input>,
) -> Result<Vec<(String, Node<'a, 'input>)>, String> {
    if !dict.has_tag_name("dict") {
        return Err("expected a plist dictionary".to_owned());
    }
    if dict
        .children()
        .any(|node| node.is_text() && !node.text().unwrap_or_default().trim().is_empty())
    {
        return Err("unexpected text in plist dictionary".to_owned());
    }
    let mut elements = dict.children().filter(Node::is_element);
    let mut entries = Vec::new();
    while let Some(key) = elements.next() {
        if !key.has_tag_name("key") || key.children().any(|n| n.is_element()) {
            return Err("invalid plist dictionary key".to_owned());
        }
        let value = elements.next().ok_or("plist key has no value")?;
        entries.push((key.text().unwrap_or_default().to_owned(), value));
    }
    Ok(entries)
}

fn parse_color(value: Node<'_, '_>) -> Result<ColorRgba, String> {
    let mut components = [None; 4];
    for (name, value) in dictionary(value)? {
        let index = match name.as_str() {
            "Red Component" => 0,
            "Green Component" => 1,
            "Blue Component" => 2,
            "Alpha Component" => 3,
            _ => continue,
        };
        if components[index].is_some()
            || !matches!(value.tag_name().name(), "real" | "integer" | "string")
            || value.children().any(|n| n.is_element())
        {
            return Err(format!("invalid or duplicate {name}"));
        }
        let number = value
            .text()
            .unwrap_or_default()
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("invalid {name}"))?;
        if !number.is_finite() {
            return Err(format!("invalid {name}"));
        }
        components[index] = Some((number.clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    Ok(ColorRgba {
        r: components[0].ok_or("missing Red Component")?,
        g: components[1].ok_or("missing Green Component")?,
        b: components[2].ok_or("missing Blue Component")?,
        a: components[3].unwrap_or(255),
    })
}

/// Parse an XML plist. Standard Apple DOCTYPE declarations are accepted without
/// resolving external entities; internal entity declarations are rejected.
pub fn parse_itermcolors(text: &str) -> Result<TerminalScheme, String> {
    if text.len() > 1024 * 1024 {
        return Err("scheme file too large".to_owned());
    }
    if text.contains("<!ENTITY") {
        return Err("XML entity declarations are not supported".to_owned());
    }
    let document = Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: true,
            nodes_limit: 16_384,
            entity_resolver: None,
        },
    )
    .map_err(|e| format!("invalid XML plist: {e}"))?;
    let plist = document.root_element();
    if !plist.has_tag_name("plist") {
        return Err("expected a plist root".to_owned());
    }
    let mut roots = plist.children().filter(Node::is_element);
    let root = roots.next().ok_or("missing plist dictionary")?;
    if roots.next().is_some() {
        return Err("plist must contain one dictionary".to_owned());
    }
    let mut colors = [None::<ColorRgba>; 23];
    for (name, value) in dictionary(root)? {
        if let Some(slot) = slot_of(&name) {
            if colors[slot].is_some() {
                return Err(format!("duplicate {name}"));
            }
            colors[slot] = Some(parse_color(value)?);
        }
    }
    let background = colors[16].ok_or("missing Background Color")?;
    let foreground = colors[17].ok_or("missing Foreground Color")?;
    let mut ansi = [ColorRgba::rgb(0); 16];
    for (index, slot) in ansi.iter_mut().enumerate() {
        *slot = colors[index].ok_or(format!("missing Ansi {index} Color"))?;
    }
    let selection_bg = colors[20].unwrap_or(foreground.with_alpha(0x55));
    Ok(TerminalScheme {
        background,
        foreground,
        cursor: colors[18].unwrap_or(foreground),
        cursor_accent: colors[19].unwrap_or(background),
        selection_bg,
        selection_inactive_bg: colors[22].unwrap_or(selection_bg.with_alpha(0x2a)),
        ansi,
    })
}

/// Serialize a scheme as an iTerm-style XML property list that
/// [`parse_itermcolors`] reads back unchanged (component values keep full
/// 8-bit precision, so parse ∘ serialize is the identity on schemes).
#[must_use]
pub fn serialize_itermcolors(scheme: &TerminalScheme) -> String {
    fn real(byte: u8) -> String {
        format!("{:.6}", f64::from(byte) / 255.0)
    }
    fn push_color(out: &mut String, name: &str, color: ColorRgba) {
        out.push_str(&format!("\t<key>{name}</key>\n\t<dict>\n"));
        out.push_str(&format!(
            "\t\t<key>Alpha Component</key>\n\t\t<real>{}</real>\n",
            real(color.a)
        ));
        out.push_str(&format!(
            "\t\t<key>Blue Component</key>\n\t\t<real>{}</real>\n",
            real(color.b)
        ));
        out.push_str("\t\t<key>Color Space</key>\n\t\t<string>sRGB</string>\n");
        out.push_str(&format!(
            "\t\t<key>Green Component</key>\n\t\t<real>{}</real>\n",
            real(color.g)
        ));
        out.push_str(&format!(
            "\t\t<key>Red Component</key>\n\t\t<real>{}</real>\n",
            real(color.r)
        ));
        out.push_str("\t</dict>\n");
    }

    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    for (index, color) in scheme.ansi.iter().enumerate() {
        push_color(&mut out, &format!("Ansi {index} Color"), *color);
    }
    push_color(&mut out, "Background Color", scheme.background);
    push_color(&mut out, "Foreground Color", scheme.foreground);
    push_color(&mut out, "Cursor Color", scheme.cursor);
    push_color(&mut out, "Cursor Text Color", scheme.cursor_accent);
    push_color(&mut out, "Selection Color", scheme.selection_bg);
    push_color(&mut out, "Selected Text Color", scheme.foreground);
    push_color(
        &mut out,
        "Inactive Selection Color",
        scheme.selection_inactive_bg,
    );
    out.push_str("</dict>\n</plist>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColorRgba;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Ansi 0 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.1</real>
		<key>Green Component</key>
		<real>0.2</real>
		<key>Blue Component</key>
		<real>0.3</real>
	</dict>
	<key>Ansi 1 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.143</real>
		<key>Green Component</key>
		<real>0.200</real>
		<key>Blue Component</key>
		<real>0.091</real>
	</dict>
	<key>Ansi 2 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.286</real>
		<key>Green Component</key>
		<real>0.400</real>
		<key>Blue Component</key>
		<real>0.182</real>
	</dict>
	<key>Ansi 3 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.429</real>
		<key>Green Component</key>
		<real>0.600</real>
		<key>Blue Component</key>
		<real>0.273</real>
	</dict>
	<key>Ansi 4 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.571</real>
		<key>Green Component</key>
		<real>0.800</real>
		<key>Blue Component</key>
		<real>0.364</real>
	</dict>
	<key>Ansi 5 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.714</real>
		<key>Green Component</key>
		<real>0.000</real>
		<key>Blue Component</key>
		<real>0.455</real>
	</dict>
	<key>Ansi 6 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.857</real>
		<key>Green Component</key>
		<real>0.200</real>
		<key>Blue Component</key>
		<real>0.545</real>
	</dict>
	<key>Ansi 7 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.000</real>
		<key>Green Component</key>
		<real>0.400</real>
		<key>Blue Component</key>
		<real>0.636</real>
	</dict>
	<key>Ansi 8 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.143</real>
		<key>Green Component</key>
		<real>0.600</real>
		<key>Blue Component</key>
		<real>0.727</real>
	</dict>
	<key>Ansi 9 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.286</real>
		<key>Green Component</key>
		<real>0.800</real>
		<key>Blue Component</key>
		<real>0.818</real>
	</dict>
	<key>Ansi 10 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.429</real>
		<key>Green Component</key>
		<real>0.000</real>
		<key>Blue Component</key>
		<real>0.909</real>
	</dict>
	<key>Ansi 11 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.571</real>
		<key>Green Component</key>
		<real>0.200</real>
		<key>Blue Component</key>
		<real>0.000</real>
	</dict>
	<key>Ansi 12 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.714</real>
		<key>Green Component</key>
		<real>0.400</real>
		<key>Blue Component</key>
		<real>0.091</real>
	</dict>
	<key>Ansi 13 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.857</real>
		<key>Green Component</key>
		<real>0.600</real>
		<key>Blue Component</key>
		<real>0.182</real>
	</dict>
	<key>Ansi 14 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.000</real>
		<key>Green Component</key>
		<real>0.800</real>
		<key>Blue Component</key>
		<real>0.273</real>
	</dict>
	<key>Ansi 15 Color</key>
	<dict>
		<key>Red Component</key>
		<real>0.143</real>
		<key>Green Component</key>
		<real>0.000</real>
		<key>Blue Component</key>
		<real>0.364</real>
	</dict>
	<key>Background Color</key>
	<dict>
		<key>Red Component</key>
		<string>0.0</string>
		<key>Green Component</key>
		<real>0.5</real>
		<key>Blue Component</key>
		<integer>1</integer>
	</dict>
	<key>Unrelated Setting</key>
	<dict><key>Red Component</key><real>9</real></dict>
	<key>Foreground Color</key>
	<dict>
		<key>Red Component</key>
		<real>1</real>
		<key>Green Component</key>
		<real>1</real>
		<key>Blue Component</key>
		<real>1</real>
		<key>Alpha Component</key>
		<real>1</real>
	</dict>
</dict>
</plist>"#;

    fn ansi_sample(count: usize) -> String {
        let mut text = String::new();
        for index in 0..16 {
            let channel = (index as f64 / 16.0).min(1.0);
            if index < count {
                text.push_str(&format!(
                    "\t<key>Ansi {index} Color</key>\n\t<dict>\n\t\t<key>Red Component</key>\n\t\t<real>{channel}</real>\n\t\t<key>Green Component</key>\n\t\t<real>{channel}</real>\n\t\t<key>Blue Component</key>\n\t\t<real>{channel}</real>\n\t</dict>\n"
                ));
            }
        }
        text
    }

    fn complete_scheme(ansi_count: usize) -> String {
        format!(
            "<plist><dict>\n\t<key>Background Color</key>\n\t<dict><key>Red Component</key><real>0</real><key>Green Component</key><real>0</real><key>Blue Component</key><real>0</real></dict>\n\t<key>Foreground Color</key>\n\t<dict><key>Red Component</key><real>1</real><key>Green Component</key><real>1</real><key>Blue Component</key><real>1</real></dict>\n{}</dict></plist>",
            ansi_sample(ansi_count)
        )
    }

    #[test]
    fn parses_real_integer_and_string_components() {
        let scheme = parse_itermcolors(SAMPLE).unwrap();
        assert_eq!(scheme.background, ColorRgba::rgb(0x0080ff));
        assert_eq!(scheme.ansi[0], ColorRgba::rgb(0x1a334d));
        assert_eq!(scheme.foreground, ColorRgba::rgb(0xffffff));
        // Derived defaults for absent cursor/selection entries.
        assert_eq!(scheme.cursor, scheme.foreground);
        assert_eq!(scheme.cursor_accent, scheme.background);
    }

    #[test]
    fn missing_required_color_fails_closed() {
        assert!(parse_itermcolors(&complete_scheme_without(0, 0, 0)).is_err());
        assert!(parse_itermcolors(&complete_scheme_without(1, 1, 1)).is_err());
        assert!(parse_itermcolors(&complete_scheme_without(0, 1, 15)).is_err());
        assert!(parse_itermcolors("not a plist").is_err());
    }

    fn complete_scheme_without(bg: u8, fg: u8, ansi_count: usize) -> String {
        complete_scheme(ansi_count)
            .replacen(
                &format!(
                    "\t<key>Background Color</key>\n\t<dict><key>Red Component</key><real>{bg}</real><key>Green Component</key><real>{bg}</real><key>Blue Component</key><real>{bg}</real></dict>"
                ),
                "",
                1,
            )
            .replacen(
                &format!(
                    "\t<key>Foreground Color</key>\n\t<dict><key>Red Component</key><real>{fg}</real><key>Green Component</key><real>{fg}</real><key>Blue Component</key><real>{fg}</real></dict>"
                ),
                "",
                1,
            )
    }

    #[test]
    fn optional_cursor_and_selection_entries_are_used_when_present() {
        let extra = "\t<key>Cursor Color</key>\n\t<dict><key>Red Component</key><real>0.5</real><key>Green Component</key><real>0.5</real><key>Blue Component</key><real>0.5</real></dict>\n\t<key>Selection Color</key>\n\t<dict><key>Red Component</key><real>0.25</real><key>Green Component</key><real>0.25</real><key>Blue Component</key><real>0.25</real></dict>\n";
        let scheme = parse_itermcolors(&complete_scheme(16).replacen(
            "</dict></plist>",
            &format!("{extra}</dict></plist>"),
            1,
        ))
        .unwrap();
        assert_eq!(scheme.cursor, ColorRgba::rgb(0x808080));
        assert_eq!(scheme.selection_bg, ColorRgba::rgb(0x404040));
    }

    #[test]
    fn rejects_malformed_xml_mispaired_keys_and_nonfinite_colors() {
        let valid = complete_scheme(16);
        assert!(parse_itermcolors(&valid.replace("</plist>", "")).is_err());
        assert!(
            parse_itermcolors(&valid.replace("</dict></plist>", "</dict><dict/></plist>")).is_err()
        );
        assert!(
            parse_itermcolors(&valid.replacen(
                "<key>Ansi 0 Color</key>",
                "<key>Ansi 0 Color</key><string>wrong value</string>",
                1
            ))
            .is_err()
        );
        assert!(
            parse_itermcolors(&valid.replacen("<real>0</real>", "<real>NaN</real>", 1)).is_err()
        );
        assert!(
            parse_itermcolors(&valid.replacen("<real>0</real>", "<real>inf</real>", 1)).is_err()
        );
        assert!(parse_itermcolors(&valid.replacen("<dict>", "<dict>unwanted text", 1)).is_err());
    }

    #[test]
    fn ignores_comments_and_unknown_keys_but_rejects_duplicate_or_nested_colors() {
        let valid = complete_scheme(16);
        let fake =
            "<!-- <key>Ansi 0 Color</key><dict><key>Red Component</key><real>1</real></dict> -->";
        let with_comment = valid.replacen("<dict>", &format!("<dict>{fake}"), 1);
        assert_eq!(
            parse_itermcolors(&with_comment).unwrap(),
            parse_itermcolors(&valid).unwrap()
        );
        let unknown = valid.replacen(
            "<dict>",
            "<dict><key>Metadata</key><string>hello</string>",
            1,
        );
        assert!(parse_itermcolors(&unknown).is_ok());
        let duplicate = valid.replacen(
            "</dict></plist>",
            "<key>Ansi 0 Color</key><dict/></dict></plist>",
            1,
        );
        assert!(parse_itermcolors(&duplicate).is_err());
        let nested = valid.replacen(
            "<key>Ansi 0 Color</key>",
            "<key>Ansi 0 Color</key><dict><key>Nested</key>",
            1,
        );
        assert!(parse_itermcolors(&nested).is_err());
    }

    #[test]
    fn rejects_internal_entity_declarations_without_external_resolution() {
        let input = complete_scheme(16).replacen(
            "<plist>",
            "<!DOCTYPE plist [<!ENTITY red '1'>]><plist>",
            1,
        );
        assert!(parse_itermcolors(&input).is_err());
    }

    #[test]
    fn oversized_input_is_rejected() {
        let large = "x".repeat(1024 * 1024 + 1);
        assert_eq!(
            parse_itermcolors(&large).unwrap_err(),
            "scheme file too large"
        );
    }

    #[test]
    fn serialization_round_trips_builtin_schemes() {
        for scheme in [
            TerminalScheme::dark(),
            TerminalScheme::light(),
            TerminalScheme::gold(),
        ] {
            let text = serialize_itermcolors(&scheme);
            assert_eq!(parse_itermcolors(&text).unwrap(), scheme);
        }
    }
}
