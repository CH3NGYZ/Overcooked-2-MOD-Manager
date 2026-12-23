//! Shared bounded Unity object/texture reading for map and chef previews.
mod sources;
mod texture;
pub(crate) use sources::{game_resource_roots, game_source_metadata, game_sources};
pub(crate) use texture::{decode_texture, texture_dimensions};

use crate::asset_bundle::{
    BundleBlockCache, MAX_BUNDLE_RANGE_BYTES, MAX_UNITY_OBJECT_BYTES, ParseError,
    read_serialized_metadata, read_serialized_object,
};
use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use unityfs::{Reader, SerializedFile, UnityValue};

#[derive(Clone, Debug)]
pub(crate) enum Source {
    File(PathBuf),
    Bundle(PathBuf, String),
}

pub(crate) fn failure() -> String {
    "assetBundle.previewUnavailable".into()
}

pub(crate) fn read_range(
    source: &Source,
    offset: usize,
    size: usize,
    cache: &mut BundleBlockCache,
) -> Result<Vec<u8>, String> {
    match source {
        Source::Bundle(path, node) => {
            crate::asset_bundle::read_bundle_file_range(path, node, offset, Some(size), Some(cache))
                .map_err(|_| failure())
        }
        Source::File(path) => file_range(path, offset, size),
    }
}

pub(crate) fn file_range(path: &Path, offset: usize, size: usize) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::open(path).map_err(|_| failure())?;
    let end = offset.checked_add(size).ok_or_else(failure)? as u64;
    if size > MAX_BUNDLE_RANGE_BYTES || end > file.metadata().map_err(|_| failure())?.len() {
        return Err(failure());
    }
    file.seek(SeekFrom::Start(offset as u64))
        .map_err(|_| failure())?;
    let mut bytes = vec![0; size];
    file.read_exact(&mut bytes).map_err(|_| failure())?;
    Ok(bytes)
}

/// Only the type/object directory is retained, never an entire large bundle.
pub(crate) fn metadata(
    source: &Source,
    cache: &mut BundleBlockCache,
) -> Result<SerializedFile, String> {
    read_serialized_metadata(|offset, size| {
        read_range(source, offset, size, cache)
            .map_err(|_| ParseError::Corrupt("SerializedFile range".into()))
    })
    .map_err(|_| failure())
}

pub(crate) fn object(
    file: &SerializedFile,
    object: &unityfs::objectreader::ObjectReader,
    backing: Option<&Source>,
    cache: &mut BundleBlockCache,
) -> Result<UnityValue, String> {
    if object.byte_size > MAX_UNITY_OBJECT_BYTES {
        return Err(failure());
    }
    if let Some(backing) = backing {
        let bytes = read_range(backing, object.byte_start, object.byte_size, cache)?;
        return read_serialized_object(file, object, bytes).ok_or_else(failure);
    }
    object
        .byte_start
        .checked_add(object.byte_size)
        .filter(|&end| end <= file.data.len())
        .ok_or_else(failure)?;
    let mut reader = Reader {
        data: file.data.clone(),
        pos: 0,
        unity_version: file.unity_version.clone(),
        endian: file.endian,
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        object.read_typetree(&mut reader, &file.ref_types)
    }))
    .map_err(|_| failure())?
    .map_err(|_| failure())
}
