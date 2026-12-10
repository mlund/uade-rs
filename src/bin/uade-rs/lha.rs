// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! LHA archives unpacked into names safe to write on any system: archive
//! names come from strangers and become paths on disk.

use std::io;

use crate::collection::RelPath;

/// A file from an archive.
pub(crate) struct Member {
    pub(crate) path: RelPath,
    pub(crate) data: Vec<u8>,
}

/// Every file in `archive`, in archive order, under a storable path.
///
/// # Errors
/// `InvalidData` on what [`uade::lha::unpack`] refuses, or a path that
/// climbs out.
pub(crate) fn unpack(archive: &[u8]) -> io::Result<Vec<Member>> {
    let members = uade::lha::unpack(archive).map_err(invalid)?;
    let storable = |name: fn(&str) -> String| -> io::Result<Vec<RelPath>> {
        members
            .iter()
            .map(|member| {
                RelPath::sanitized(&name(&member.name))
                    .ok_or_else(|| invalid(format!("unsafe path in archive: {:?}", member.name)))
            })
            .collect()
    };
    // Dropping volumes can merge names; then every volume becomes a folder,
    // so a disk's files stay together under their own names.
    let mut paths = storable(str::to_owned)?;
    let mut seen = std::collections::HashSet::new();
    if !paths
        .iter()
        .all(|path| seen.insert(path.as_str().to_lowercase()))
    {
        paths = storable(|name| name.replace(':', "/"))?;
    }
    Ok(members
        .into_iter()
        .zip(paths)
        .map(|(member, path)| Member {
            path,
            data: member.data,
        })
        .collect())
}

fn invalid(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
pub(crate) mod tests;
