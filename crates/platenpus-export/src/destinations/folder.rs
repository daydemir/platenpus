use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use platenpus_contracts::{ExportIntentAndReceipt, NonBlankText};

use crate::ExportError;
use crate::pipeline::{Payload, artifact_stem};
use crate::xmp::{XmpMetadata, render_linked_xmp};

pub(super) fn canonical_destination(path: &Path) -> Result<PathBuf, ExportError> {
    let mut ancestor = path;
    let mut suffix = Vec::new();
    loop {
        match fs::canonicalize(ancestor) {
            Ok(mut directory) => {
                directory.extend(suffix.into_iter().rev());
                return Ok(directory);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                suffix.push(ancestor.file_name().ok_or(ExportError::InvalidProjection)?);
                ancestor = ancestor.parent().ok_or(ExportError::InvalidProjection)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

pub(super) struct FolderFiles<'a> {
    pub(super) id: NonBlankText,
    files: Vec<(String, Cow<'a, [u8]>)>,
}

impl<'a> FolderFiles<'a> {
    pub(super) fn new(
        receipt: &ExportIntentAndReceipt,
        payload: &'a Payload,
    ) -> Result<Self, ExportError> {
        let stem = artifact_stem(receipt)?;
        let front_name = payload
            .front
            .as_ref()
            .map(|front| format!("{stem}.{}", front.format.extension()));
        let back_name = payload
            .back
            .as_ref()
            .map(|back| format!("{stem}_back.{}", back.format.extension()));
        let mut files = Vec::new();
        if let (Some(name), Some(media)) = (&front_name, &payload.front) {
            files.push((name.clone(), Cow::Borrowed(media.bytes.as_slice())));
            let anchor = receipt
                .field_projection_policy
                .edtf_display_anchor_used
                .as_ref();
            let xmp = render_linked_xmp(&payload.metadata, back_name.as_deref(), false, anchor)?;
            files.push((format!("{stem}.xmp"), xmp.into_bytes().into()));
        }
        if let (Some(name), Some(media)) = (&back_name, &payload.back) {
            files.push((name.clone(), Cow::Borrowed(media.bytes.as_slice())));
            let back = XmpMetadata {
                back_transcription: payload.metadata.back_transcription.clone(),
                ..XmpMetadata::default()
            };
            let xmp = render_linked_xmp(&back, front_name.as_deref(), true, None)?;
            files.push((format!("{stem}_back.xmp"), xmp.into_bytes().into()));
        }
        let id = NonBlankText::new(
            front_name
                .or(back_name)
                .ok_or(ExportError::InvalidPayload)?,
        )?;
        Ok(Self { id, files })
    }

    pub(super) fn present(&self, directory: &Path) -> Result<bool, ExportError> {
        let mut all = true;
        for (name, bytes) in &self.files {
            all &= identical(&directory.join(name), bytes)?;
        }
        Ok(all)
    }

    pub(super) fn publish(&self, directory: &Path) -> Result<(), ExportError> {
        if self.present(directory)? {
            return Ok(());
        }
        fs::create_dir_all(directory)?;
        for (name, bytes) in &self.files {
            write_file(directory, name, bytes)?;
        }
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }
}

fn identical(path: &Path, bytes: &[u8]) -> Result<bool, ExportError> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if meta.is_file() && meta.len() == bytes.len() as u64 && fs::read(path)? == bytes =>
        {
            Ok(true)
        }
        Ok(_) => Err(ExportError::DestinationConflict),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn write_file(directory: &Path, name: &str, bytes: &[u8]) -> Result<(), ExportError> {
    let path = directory.join(name);
    if identical(&path, bytes)? {
        return Ok(());
    }
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let (temp, mut file) = loop {
        let suffix = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = directory.join(format!(".{name}.{}.{suffix}.tmp", std::process::id()));
        match File::create_new(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::hard_link(&temp, &path));
    let cleanup = fs::remove_file(&temp);
    match result {
        Ok(()) => Ok(cleanup?),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && identical(&path, bytes)? => {
            Ok(cleanup?)
        }
        Err(error) => Err(error.into()),
    }
}
