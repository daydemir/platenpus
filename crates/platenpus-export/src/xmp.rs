use std::fmt::Write;

use platenpus_contracts::{
    EdtfDate, EdtfPrecision, EdtfQualifier, Latitude, LiteralText, Longitude, NonBlankText,
    OutputDimensions, UnitInterval,
};
use serde::{Deserialize, Serialize};

use crate::ExportError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gps {
    pub lat: Latitude,
    pub lon: Longitude,
    pub location: NonBlankText,
    pub city: Option<NonBlankText>,
    pub country: Option<NonBlankText>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceRegion {
    pub name: NonBlankText,
    pub x: UnitInterval,
    pub y: UnitInterval,
    pub width: UnitInterval,
    pub height: UnitInterval,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct XmpMetadata {
    pub edtf: Option<EdtfDate>,
    pub gps: Option<Gps>,
    pub description: Option<LiteralText>,
    pub keywords: Vec<NonBlankText>,
    pub face_regions: Vec<FaceRegion>,
    pub face_dimensions: Option<OutputDimensions>,
    pub back_transcription: Option<LiteralText>,
}

const HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about=""
 xmlns:dc="http://purl.org/dc/elements/1.1/"
 xmlns:xmp="http://ns.adobe.com/xap/1.0/"
 xmlns:exif="http://ns.adobe.com/exif/1.0/"
 xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
 xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
 xmlns:Iptc4xmpCore="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"
 xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
 xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#"
 xmlns:stDim="http://ns.adobe.com/xap/1.0/sType/Dimensions#"
 xmlns:platenpus="https://platenpus.com/ns/export/1.0/">
"#;

fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
}

fn element(out: &mut String, name: &str, value: &str) -> Result<(), ExportError> {
    out.push('<');
    out.push_str(name);
    out.push('>');
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\r' => out.push_str("&#13;"),
            c if xml_char(c) => out.push(c),
            _ => return Err(ExportError::InvalidXmp),
        }
    }
    out.push_str("</");
    out.push_str(name.split(' ').next().ok_or(ExportError::InvalidXmp)?);
    out.push_str(">\n");
    Ok(())
}

pub(crate) fn iso_date(date: &EdtfDate) -> Option<&str> {
    (date.qualifier() == EdtfQualifier::None
        && matches!(
            date.precision(),
            EdtfPrecision::Year | EdtfPrecision::Month | EdtfPrecision::Day
        ))
    .then(|| date.as_str())
}

fn coordinate(value: f64, directions: [char; 2]) -> String {
    let degrees = value.abs().trunc();
    let minutes = (value.abs() - degrees) * 60.0;
    let direction = directions[usize::from(value.is_sign_negative())];
    format!("{degrees},{minutes}{direction}")
}

pub fn render_xmp(metadata: &XmpMetadata) -> Result<String, ExportError> {
    render_linked_xmp(metadata, None, false, None)
}

pub(crate) fn render_linked_xmp(
    metadata: &XmpMetadata,
    related_asset: Option<&str>,
    back: bool,
    anchor: Option<&EdtfDate>,
) -> Result<String, ExportError> {
    let mut xml = String::from(HEADER);
    if !back {
        element(&mut xml, "tiff:Orientation", "1")?;
    }
    if let Some(related) = related_asset {
        element(&mut xml, "platenpus:RelatedAsset", related)?;
    }
    if let Some(date) = &metadata.edtf {
        if let Some(iso) = iso_date(anchor.unwrap_or(date)) {
            element(&mut xml, "xmp:CreateDate", iso)?;
            element(&mut xml, "exif:DateTimeOriginal", iso)?;
            xml.push_str("<dc:date><rdf:Seq>");
            element(&mut xml, "rdf:li", iso)?;
            xml.push_str("</rdf:Seq></dc:date>\n");
        }
        element(&mut xml, "platenpus:EdtfDate", date.as_str())?;
    }
    if let Some(gps) = &metadata.gps {
        element(
            &mut xml,
            "exif:GPSLatitude",
            &coordinate(gps.lat.get(), ['N', 'S']),
        )?;
        element(
            &mut xml,
            "exif:GPSLongitude",
            &coordinate(gps.lon.get(), ['E', 'W']),
        )?;
        element(&mut xml, "platenpus:Latitude", &gps.lat.get().to_string())?;
        element(&mut xml, "platenpus:Longitude", &gps.lon.get().to_string())?;
        element(&mut xml, "Iptc4xmpCore:Location", gps.location.as_str())?;
        if let Some(city) = &gps.city {
            element(&mut xml, "photoshop:City", city.as_str())?;
        }
        if let Some(country) = &gps.country {
            element(&mut xml, "photoshop:Country", country.as_str())?;
        }
    }
    if let Some(description) = &metadata.description {
        xml.push_str("<dc:description><rdf:Alt>");
        element(
            &mut xml,
            r#"rdf:li xml:lang="x-default""#,
            description.as_str(),
        )?;
        xml.push_str("</rdf:Alt></dc:description>\n");
    }
    if let Some(back) = &metadata.back_transcription {
        element(&mut xml, "platenpus:BackTranscription", back.as_str())?;
    }
    if !metadata.keywords.is_empty() {
        xml.push_str("<dc:subject><rdf:Bag>");
        for keyword in &metadata.keywords {
            element(&mut xml, "rdf:li", keyword.as_str())?;
        }
        xml.push_str("</rdf:Bag></dc:subject>\n");
    }
    if !metadata.face_regions.is_empty() || metadata.face_dimensions.is_some() {
        let dimensions = metadata.face_dimensions.ok_or(ExportError::InvalidXmp)?;
        writeln!(
            xml,
            r#"<mwg-rs:Regions rdf:parseType="Resource">
<mwg-rs:AppliedToDimensions stDim:w="{}" stDim:h="{}" stDim:unit="pixel"/>
<mwg-rs:RegionList><rdf:Bag>"#,
            dimensions.width, dimensions.height
        )
        .map_err(|_| ExportError::InvalidXmp)?;
        for face in &metadata.face_regions {
            xml.push_str("<rdf:li rdf:parseType=\"Resource\">\n");
            element(&mut xml, "mwg-rs:Name", face.name.as_str())?;
            element(&mut xml, "mwg-rs:Type", "Face")?;
            writeln!(xml, r#"<mwg-rs:Area stArea:x="{}" stArea:y="{}" stArea:w="{}" stArea:h="{}" stArea:unit="normalized"/>
</rdf:li>"#, face.x.get(), face.y.get(), face.width.get(), face.height.get()).map_err(|_| ExportError::InvalidXmp)?;
        }
        xml.push_str("</rdf:Bag></mwg-rs:RegionList></mwg-rs:Regions>\n");
    }
    xml.push_str("</rdf:Description></rdf:RDF></x:xmpmeta>\n");
    Ok(xml)
}

#[derive(Default)]
struct Node<'a> {
    name: &'a str,
    attributes: &'a str,
    children: Vec<Node<'a>>,
    text: String,
}

fn entities(mut text: &str) -> Result<String, ExportError> {
    let mut result = String::new();
    while let Some((before, tail)) = text.split_once('&') {
        result.push_str(before);
        let (entity, rest) = tail.split_once(';').ok_or(ExportError::InvalidXmp)?;
        let number = |value: &str, base| {
            u32::from_str_radix(value, base)
                .ok()
                .and_then(char::from_u32)
                .filter(|&c| xml_char(c))
        };
        result.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            entity if entity.starts_with("#x") => {
                number(&entity[2..], 16).ok_or(ExportError::InvalidXmp)?
            }
            entity if entity.starts_with('#') => {
                number(&entity[1..], 10).ok_or(ExportError::InvalidXmp)?
            }
            _ => return Err(ExportError::InvalidXmp),
        });
        text = rest;
    }
    result.push_str(text);
    Ok(result)
}

impl<'a> Node<'a> {
    fn packet(mut xml: &'a str) -> Result<Self, ExportError> {
        let mut stack = vec![Self::default()];
        while let Some((text, rest)) = xml.split_once('<') {
            let node = stack.last_mut().ok_or(ExportError::InvalidXmp)?;
            node.text.push_str(&entities(text)?);
            let (tag, tail) = rest.split_once('>').ok_or(ExportError::InvalidXmp)?;
            xml = tail;
            if tag.starts_with('?') && tag.ends_with('?') {
                continue;
            }
            if let Some(name) = tag.strip_prefix('/') {
                let child = stack
                    .pop()
                    .filter(|child| child.name == name)
                    .ok_or(ExportError::InvalidXmp)?;
                stack
                    .last_mut()
                    .ok_or(ExportError::InvalidXmp)?
                    .children
                    .push(child);
            } else {
                let empty = tag.ends_with('/');
                let tag = tag.trim_end_matches('/');
                let (name, attributes) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
                if name.is_empty() || name.starts_with(['!', '?']) || stack.len() > 16 {
                    return Err(ExportError::InvalidXmp);
                }
                let child = Self {
                    name,
                    attributes,
                    ..Self::default()
                };
                if empty {
                    stack
                        .last_mut()
                        .ok_or(ExportError::InvalidXmp)?
                        .children
                        .push(child);
                } else {
                    stack.push(child);
                }
            }
        }
        if stack.len() != 1 || !xml.trim().is_empty() {
            return Err(ExportError::InvalidXmp);
        }
        stack.pop().ok_or(ExportError::InvalidXmp)
    }

    fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|child| child.name == name)
    }

    fn required(&self, name: &str) -> Result<&Self, ExportError> {
        self.child(name).ok_or(ExportError::InvalidXmp)
    }

    fn text(&self, name: &str) -> Option<&str> {
        self.child(name).map(|node| node.text.as_str())
    }

    fn attribute(&self, name: &str) -> Result<&str, ExportError> {
        self.attributes
            .split_ascii_whitespace()
            .filter_map(|field| field.split_once('='))
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value.strip_prefix('"')?.strip_suffix('"'))
            .ok_or(ExportError::InvalidXmp)
    }

    fn number<T: std::str::FromStr>(&self, name: &str) -> Result<T, ExportError> {
        self.attribute(name)?
            .parse()
            .map_err(|_| ExportError::InvalidXmp)
    }
}

pub fn parse_xmp(xml: &str) -> Result<XmpMetadata, ExportError> {
    let packet = Node::packet(xml)?;
    let description = packet
        .required("x:xmpmeta")?
        .required("rdf:RDF")?
        .required("rdf:Description")?;
    let gps = match (
        description.text("platenpus:Latitude"),
        description.text("platenpus:Longitude"),
        description.text("Iptc4xmpCore:Location"),
    ) {
        (Some(lat), Some(lon), Some(location)) => Some(Gps {
            lat: Latitude::new(lat.parse().map_err(|_| ExportError::InvalidXmp)?)?,
            lon: Longitude::new(lon.parse().map_err(|_| ExportError::InvalidXmp)?)?,
            location: NonBlankText::new(location)?,
            city: description
                .text("photoshop:City")
                .map(NonBlankText::new)
                .transpose()?,
            country: description
                .text("photoshop:Country")
                .map(NonBlankText::new)
                .transpose()?,
        }),
        (None, None, None) => None,
        _ => return Err(ExportError::InvalidXmp),
    };
    let mut metadata = XmpMetadata {
        edtf: description
            .text("platenpus:EdtfDate")
            .map(EdtfDate::parse)
            .transpose()?,
        gps,
        description: description
            .child("dc:description")
            .map(|node| {
                LiteralText::new(node.required("rdf:Alt")?.required("rdf:li")?.text.as_str())
                    .map_err(ExportError::from)
            })
            .transpose()?,
        back_transcription: description
            .text("platenpus:BackTranscription")
            .map(LiteralText::new)
            .transpose()?,
        ..XmpMetadata::default()
    };
    if let Some(subject) = description.child("dc:subject") {
        for keyword in &subject.required("rdf:Bag")?.children {
            metadata
                .keywords
                .push(NonBlankText::new(keyword.text.as_str())?);
        }
    }
    if let Some(regions) = description.child("mwg-rs:Regions") {
        let dimensions = regions.required("mwg-rs:AppliedToDimensions")?;
        metadata.face_dimensions = Some(OutputDimensions::new(
            dimensions.number("stDim:w")?,
            dimensions.number("stDim:h")?,
        )?);
        for region in &regions
            .required("mwg-rs:RegionList")?
            .required("rdf:Bag")?
            .children
        {
            let area = region.required("mwg-rs:Area")?;
            if region.text("mwg-rs:Type") != Some("Face")
                || area.attribute("stArea:unit")? != "normalized"
            {
                return Err(ExportError::InvalidXmp);
            }
            metadata.face_regions.push(FaceRegion {
                name: NonBlankText::new(region.required("mwg-rs:Name")?.text.as_str())?,
                x: UnitInterval::new(area.number("stArea:x")?)?,
                y: UnitInterval::new(area.number("stArea:y")?)?,
                width: UnitInterval::new(area.number("stArea:w")?)?,
                height: UnitInterval::new(area.number("stArea:h")?)?,
            });
        }
    }
    Ok(metadata)
}
