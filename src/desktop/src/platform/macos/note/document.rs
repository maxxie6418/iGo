//! Keep only text and the editor's font traits. Never invoke the generic
//! document importer (HTML, RTFD or URLs) for clipboard or disk content.
use crate::platform::note_common::text_rtf;
use objc2::{AnyThread, MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSAttributedStringAppKitDocumentFormats, NSColor, NSFont, NSFontAttributeName, NSFontManager,
    NSFontTraitMask, NSForegroundColorAttributeName, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSStrikethroughStyleAttributeName,
    NSUnderlineStyleAttributeName,
};
use objc2_foundation::{
    NSAttributedString, NSData, NSDictionary, NSMutableAttributedString, NSNumber, NSRange,
    NSString,
};

const MAX_RTF: usize = 16 * 1024 * 1024;
const TOO_LARGE: &str = "便签超过 16 MiB，请减少内容后重试";
pub type Attributes = NSDictionary<NSString, AnyObject>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Face {
    pub heading: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

fn manager() -> Retained<NSFontManager> {
    NSFontManager::sharedFontManager(MainThreadMarker::new().expect("AppKit main thread"))
}

impl Face {
    fn from_font(font: Option<Retained<AnyObject>>) -> Self {
        let Some(font) = font.and_then(|v| v.downcast::<NSFont>().ok()) else {
            return Self::default();
        };
        let traits = manager().traitsOfFont(&font);
        Self {
            heading: font.pointSize() >= 18.,
            bold: traits.contains(NSFontTraitMask::BoldFontMask),
            italic: traits.contains(NSFontTraitMask::ItalicFontMask),
            ..Self::default()
        }
    }

    // PingFang has no italic face. The standard TextKit 1 editor supports
    // synthetic slant, exported as a true italic font for RTF interchange.
    #[allow(deprecated)]
    pub fn typing(attrs: &Attributes) -> Self {
        let enabled = |key: &NSString| {
            attrs
                .objectForKey(key)
                .and_then(|n| n.downcast::<NSNumber>().ok())
                .is_some_and(|n| n.boolValue())
        };
        // SAFETY: These are immutable framework attribute keys.
        unsafe {
            let mut face = Self::from_font(attrs.objectForKey(NSFontAttributeName));
            face.italic |= attrs
                .objectForKey(objc2_app_kit::NSObliquenessAttributeName)
                .is_some();
            face.underline = enabled(NSUnderlineStyleAttributeName);
            face.strike = enabled(NSStrikethroughStyleAttributeName);
            face
        }
    }

    pub fn at(text: &NSAttributedString, index: usize, range: &mut NSRange) -> Self {
        // SAFETY: Callers use UTF-16 offsets within text. AppKit writes the
        // effective font range synchronously to our stack variable.
        Self::typing(&*unsafe { text.attributesAtIndex_effectiveRange(index, range) })
    }

    pub fn attributes(self, color: &NSColor) -> Retained<Attributes> {
        self.attributes_for(color, false)
    }

    #[allow(deprecated)]
    fn attributes_for(self, color: &NSColor, rtf: bool) -> Retained<Attributes> {
        let size = if self.heading { 19. } else { 15. };
        let mut font = if self.bold {
            NSFont::boldSystemFontOfSize(size)
        } else {
            NSFont::systemFontOfSize(size)
        };
        if self.italic && rtf {
            font = manager().convertFont_toHaveTrait(&font, NSFontTraitMask::ItalicFontMask);
        }
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setMinimumLineHeight(if self.heading { 26. } else { 21. });
        paragraph.setLineSpacing(3.);
        paragraph.setParagraphSpacing(6.);
        let line = NSNumber::new_i32(1);
        let slant = NSNumber::new_f64(0.20);
        // SAFETY: The keys are immutable AppKit constants and values have
        // the exact object types required by these attributes.
        unsafe {
            let mut keys = vec![
                NSFontAttributeName,
                NSForegroundColorAttributeName,
                NSParagraphStyleAttributeName,
            ];
            let mut values: Vec<&AnyObject> = vec![&font, color, &paragraph];
            for (enabled, key, value) in [
                (
                    self.italic && !rtf,
                    objc2_app_kit::NSObliquenessAttributeName,
                    &slant,
                ),
                (self.underline, NSUnderlineStyleAttributeName, &line),
                (self.strike, NSStrikethroughStyleAttributeName, &line),
            ] {
                if enabled {
                    keys.push(key);
                    values.push(value);
                }
            }
            Attributes::from_slices(&keys, &values)
        }
    }

    pub fn string(self, value: &str) -> Retained<NSAttributedString> {
        // SAFETY: The typed attribute dictionary is built locally above.
        unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(value),
                Some(&self.attributes(&NSColor::labelColor())),
            )
        }
    }
}

pub fn styled(
    source: &NSAttributedString,
    rtf: bool,
    transform: impl Fn(Face) -> Face,
) -> Retained<NSMutableAttributedString> {
    let result = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &source.string(),
    );
    let color = if rtf {
        NSColor::blackColor()
    } else {
        NSColor::labelColor()
    };
    let mut offset = 0;
    let mut cache = [const { None }; 32];
    while offset < source.length() {
        let mut range = NSRange::default();
        let face = transform(Face::at(source, offset, &mut range));
        let index = face.heading as usize
            + 2 * face.bold as usize
            + 4 * face.italic as usize
            + 8 * face.underline as usize
            + 16 * face.strike as usize;
        let attrs = cache[index].get_or_insert_with(|| face.attributes_for(&color, rtf));
        // SAFETY: Source and destination have identical UTF-16 lengths and
        // the attribute dictionary contains only our font, color and paragraph.
        unsafe { result.setAttributes_range(Some(attrs), range) };
        offset = range.end();
    }
    result
}

pub fn decode(bytes: &[u8]) -> Result<Retained<NSMutableAttributedString>, String> {
    if bytes.len() > MAX_RTF {
        return Err(TOO_LARGE.into());
    }
    let invalid = "便签不是可读取的文本 RTF，已保留原文件";
    if !text_rtf(bytes) {
        return Err(invalid.into());
    }
    // SAFETY: No document-attribute output is requested. Import only RTF,
    // then rebuild the string without links, attachments or foreign styles.
    let original = unsafe {
        NSAttributedString::initWithRTF_documentAttributes(
            NSAttributedString::alloc(),
            &NSData::with_bytes(bytes),
            None,
        )
    }
    .ok_or(invalid)?;
    Ok(styled(&original, false, |face| face))
}

pub fn encode(source: &NSAttributedString) -> Result<Retained<NSData>, String> {
    let safe = styled(source, true, |face| face);
    // SAFETY: The empty document-attributes dictionary contains no arbitrary
    // values and the range exactly covers our immutable text snapshot.
    let data = unsafe {
        safe.RTFFromRange_documentAttributes(NSRange::new(0, safe.length()), &NSDictionary::new())
    }
    .ok_or("无法生成便签 RTF")?;
    if data.length() > MAX_RTF {
        return Err(TOO_LARGE.into());
    }
    Ok(data)
}
