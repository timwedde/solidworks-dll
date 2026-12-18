//! Named document properties from the optional XML streams, independent of display geometry.

use sldw_core::{Document, Error, ZLB};

/// Read useful document fields and custom properties as saved text. Configuration-specific
/// names include their configuration ID. Skip unreadable metadata without hiding other fields.
pub fn read(data: &[u8]) -> Result<Vec<(String, String)>, Error> {
    let file = Document::open(data)?;
    let mut fields = Vec::new();
    for (path, _) in file.streams() {
        let path = path.strip_suffix(ZLB).unwrap_or(path);
        let Some(stream) = path.strip_prefix("docProps/") else { continue };
        let config = stream.strip_prefix("Config-").and_then(|s| s.strip_suffix("-Properties.xml")).and_then(|id| id.parse::<u32>().ok());
        if config.is_none() && !matches!(stream, "custom.xml" | "ISolidWorksInformation.xml" | "core.xml") {
            continue;
        }
        let Ok(bytes) = file.content(path) else { continue };
        let Ok(text) = std::str::from_utf8(&bytes) else { continue };
        let Ok(doc) = roxmltree::Document::parse(text) else { continue };
        for node in doc.descendants().filter(|n| n.is_element()) {
            let tag = node.tag_name().name();
            let (name, value) = if stream == "core.xml" {
                let name = match tag {
                    "title" => "Title",
                    "subject" => "Subject",
                    "creator" => "Author",
                    "keywords" => "Keywords",
                    "description" => "Description",
                    "lastModifiedBy" => "Last saved by",
                    "created" => "Created",
                    "modified" => "Modified",
                    _ => continue,
                };
                (name, node.text())
            } else {
                if tag != "property" {
                    continue;
                }
                let name = node.attribute("name").unwrap_or_default().trim();
                let name = if stream == "ISolidWorksInformation.xml" {
                    match name {
                        "SW-BOM Part Number" => "BOM part number",
                        "SW-Configuration Name" => "Configuration",
                        "SW-Comments" => "Comments",
                        _ => continue,
                    }
                } else {
                    name
                };
                (name, node.first_element_child().and_then(|child| child.text()))
            };
            let value = value.unwrap_or_default().trim();
            if !name.is_empty() && !value.is_empty() {
                let key = match config {
                    Some(id) => format!("Config {id} / {name}"),
                    None => name.to_owned(),
                };
                fields.push((key, value.to_owned()));
            }
        }
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_configuration_values_distinct_and_ignores_unnamed_properties() {
        let custom = br#"<Properties xmlns:vt="types"><property name=""><vt:i2>65001</vt:i2></property>
            <property name="Stock"><vt:lpstr>A &amp; B</vt:lpstr></property></Properties>"#;
        let config = br#"<ConfigProperties><property name="Stock"><i4>12</i4></property></ConfigProperties>"#;
        let file = sldw_core::testing::compound_file(&[("docProps/custom.xml", custom), ("docProps/Config-3-Properties.xml", config)]);
        let mut fields = read(&file).unwrap();
        fields.sort();
        assert_eq!(fields, [("Config 3 / Stock".into(), "12".into()), ("Stock".into(), "A & B".into())]);
    }
}
