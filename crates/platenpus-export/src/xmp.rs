use std::fmt::Write;

use platenpus_contracts::{
    EdtfDate, EdtfPrecision, EdtfQualifier, Latitude, LiteralText, Longitude, NonBlankText,
    OutputDimensions, PersonId, UnitInterval,
};
use roxmltree::{Document, Node};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_person_id: Option<PersonId>,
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

pub(crate) fn display_iso_date<'a>(
    date: Option<&'a EdtfDate>,
    anchor: Option<&'a EdtfDate>,
) -> Option<&'a str> {
    iso_date(anchor.unwrap_or(date?))
}

pub(crate) fn display_iso_day<'a>(
    date: Option<&'a EdtfDate>,
    anchor: Option<&'a EdtfDate>,
) -> Option<&'a str> {
    display_iso_date(date, anchor).filter(|date| date.len() == 10)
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
        if let Some(iso) = display_iso_date(Some(date), anchor) {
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

const XMP_META: &str = "adobe:ns:meta/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
const IPTC: &str = "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/";
const MWG: &str = "http://www.metadataworkinggroup.com/schemas/regions/";
const AREA: &str = "http://ns.adobe.com/xmp/sType/Area#";
const DIM: &str = "http://ns.adobe.com/xap/1.0/sType/Dimensions#";
const PLATENPUS: &str = "https://platenpus.com/ns/export/1.0/";

fn child<'a, 'input>(node: Node<'a, 'input>, name: (&str, &str)) -> Option<Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

fn required<'a, 'input>(
    node: Node<'a, 'input>,
    name: (&str, &str),
) -> Result<Node<'a, 'input>, ExportError> {
    child(node, name).ok_or(ExportError::InvalidXmp)
}

fn content(node: Node<'_, '_>) -> Result<String, ExportError> {
    if node.children().any(|child| child.is_element()) {
        return Err(ExportError::InvalidXmp);
    }
    Ok(node
        .children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .collect())
}

fn text(node: Node<'_, '_>, name: (&str, &str)) -> Result<Option<String>, ExportError> {
    child(node, name).map(content).transpose()
}

fn number<T: std::str::FromStr>(node: Node<'_, '_>, name: (&str, &str)) -> Result<T, ExportError> {
    node.attribute(name)
        .ok_or(ExportError::InvalidXmp)?
        .parse()
        .map_err(|_| ExportError::InvalidXmp)
}

pub fn parse_xmp(xml: &str) -> Result<XmpMetadata, ExportError> {
    let packet = Document::parse(xml).map_err(|_| ExportError::InvalidXmp)?;
    let root = packet.root_element();
    if !root.has_tag_name((XMP_META, "xmpmeta")) {
        return Err(ExportError::InvalidXmp);
    }
    let description = required(required(root, (RDF, "RDF"))?, (RDF, "Description"))?;
    let gps = match (
        text(description, (PLATENPUS, "Latitude"))?,
        text(description, (PLATENPUS, "Longitude"))?,
        text(description, (IPTC, "Location"))?,
    ) {
        (Some(lat), Some(lon), Some(location)) => Some(Gps {
            lat: Latitude::new(lat.parse().map_err(|_| ExportError::InvalidXmp)?)?,
            lon: Longitude::new(lon.parse().map_err(|_| ExportError::InvalidXmp)?)?,
            location: NonBlankText::new(location)?,
            city: text(description, (PHOTOSHOP, "City"))?
                .map(NonBlankText::new)
                .transpose()?,
            country: text(description, (PHOTOSHOP, "Country"))?
                .map(NonBlankText::new)
                .transpose()?,
        }),
        (None, None, None) => None,
        _ => return Err(ExportError::InvalidXmp),
    };
    let mut metadata = XmpMetadata {
        edtf: text(description, (PLATENPUS, "EdtfDate"))?
            .as_deref()
            .map(EdtfDate::parse)
            .transpose()?,
        gps,
        description: child(description, (DC, "description"))
            .map(|node| {
                LiteralText::new(content(required(
                    required(node, (RDF, "Alt"))?,
                    (RDF, "li"),
                )?)?)
                .map_err(ExportError::from)
            })
            .transpose()?,
        back_transcription: text(description, (PLATENPUS, "BackTranscription"))?
            .map(LiteralText::new)
            .transpose()?,
        ..XmpMetadata::default()
    };
    if let Some(subject) = child(description, (DC, "subject")) {
        for keyword in required(subject, (RDF, "Bag"))?
            .children()
            .filter(Node::is_element)
        {
            if !keyword.has_tag_name((RDF, "li")) {
                return Err(ExportError::InvalidXmp);
            }
            metadata
                .keywords
                .push(NonBlankText::new(content(keyword)?)?);
        }
    }
    if let Some(regions) = child(description, (MWG, "Regions")) {
        let dimensions = required(regions, (MWG, "AppliedToDimensions"))?;
        metadata.face_dimensions = Some(OutputDimensions::new(
            number(dimensions, (DIM, "w"))?,
            number(dimensions, (DIM, "h"))?,
        )?);
        let list = required(required(regions, (MWG, "RegionList"))?, (RDF, "Bag"))?;
        for region in list.children().filter(Node::is_element) {
            let area = required(region, (MWG, "Area"))?;
            if !region.has_tag_name((RDF, "li"))
                || text(region, (MWG, "Type"))?.as_deref() != Some("Face")
                || area.attribute((AREA, "unit")) != Some("normalized")
            {
                return Err(ExportError::InvalidXmp);
            }
            metadata.face_regions.push(FaceRegion {
                name: NonBlankText::new(content(required(region, (MWG, "Name"))?)?)?,
                local_person_id: None,
                x: UnitInterval::new(number(area, (AREA, "x"))?)?,
                y: UnitInterval::new(number(area, (AREA, "y"))?)?,
                width: UnitInterval::new(number(area, (AREA, "w"))?)?,
                height: UnitInterval::new(number(area, (AREA, "h"))?)?,
            });
        }
    }
    Ok(metadata)
}
