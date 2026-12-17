//! The display list also contains folder markers and references to suppressed parts.
//! Resolve visibility before asking the caller for any missing files.

use crate::displaylist::Component;
use std::collections::HashMap;

pub fn filter(components: &mut Vec<Component>, tree: &[u8]) {
    let Ok(xml) = std::str::from_utf8(tree) else { return };
    let Ok(doc) = roxmltree::Document::parse(xml) else { return };
    let mut excluded = HashMap::new();
    for reference in doc.descendants().filter(|n| n.tag_name().name() == "swReference") {
        let parent = reference.parent().and_then(|p| p.attribute("swName"));
        let (Some(parent), Some(name), Some(number)) = (parent, reference.attribute("swComponentName"), reference.attribute("swReferenceNumber")) else { continue };
        let hidden = ["swSuppressed", "swHidden"].iter().any(|&key| reference.attribute(key) == Some("YES"));
        // A parent can occur in multiple configurations. Keep ambiguous instances.
        excluded.entry(format!("{name}-{number}@{parent}")).and_modify(|all| *all &= hidden).or_insert(hidden);
    }
    components.retain(|c| {
        let marker = !c.assembly && c.part.is_none() && c.file.is_empty() && c.name.is_empty();
        !marker && !c.path.split('/').any(|segment| excluded.get(segment) == Some(&true))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_is_scoped_to_the_parent_and_inherited_by_children() {
        let mut components: Vec<_> =
            ["Arm-1@Robot/Pin-1@Arm", "Pin-1@Robot", "Pin-1@Base", "Bolt-1@Robot"].map(|path| Component { path: path.into(), file: "part.SLDPRT".into(), ..Component::default() }).into();
        filter(
            &mut components,
            br#"<swModel swName="Robot">
            <swReference swComponentName="Arm" swReferenceNumber="1" swHidden="YES"/>
            <swReference swComponentName="Pin" swReferenceNumber="1" swSuppressed="YES"/>
        </swModel>"#,
        );
        assert_eq!(components.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["Pin-1@Base", "Bolt-1@Robot"]);
    }
}
