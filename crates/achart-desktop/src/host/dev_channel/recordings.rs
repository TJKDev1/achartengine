//! One recording at a time, owned by this channel and the original graph instance.

use std::rc::Weak;

use achart_core::{Licence, LicenceRule, NodeId};
use achart_dev_channel::{ErrorAnswer, ErrorKind, Json};
use achart_host::{MAX_RECORDING_BYTES, RecordConfig, RecordError, RecordingEncodeError};

use super::answers::{settings_visible, step_json};
use super::json::{Args, bad_request, error, node, object, text};
use super::{Host, is_sensitive};
use crate::dev_channel::write_recording;

/// Bound disk usage even if a client keeps starting and stopping empty recordings.
const MAX_FILES: usize = 64;

#[derive(Debug, Default)]
pub(super) struct Recordings {
    current: Option<(NodeId, Weak<()>)>,
    files: usize,
    bytes: usize,
}

impl Recordings {
    #[cfg(test)]
    pub(super) fn usage(&self) -> (usize, usize) {
        (self.files, self.bytes)
    }

    #[cfg(test)]
    pub(super) fn set_usage(&mut self, files: usize, bytes: usize) {
        self.files = files;
        self.bytes = bytes;
    }

    fn current(&self) -> Option<NodeId> {
        let (id, alive) = self.current.as_ref()?;
        alive.upgrade().map(|_| *id)
    }

    pub(super) fn discard(&self, host: &Host) {
        if let Some(link) = self.current().and_then(|id| host.node_link(id)) {
            drop(link.stop_recording());
        }
    }
}

impl Host {
    pub(super) fn record_request(
        &mut self,
        op: &str,
        args: &Args<'_>,
    ) -> Result<Json, ErrorAnswer> {
        let dev = self.dev.as_ref().ok_or_else(closed)?;
        let current = dev.recordings.current();
        let step = step_json(dev);
        if op == "record.list" {
            let nodes = current.filter(|&id| {
                self.node_link(id)
                    .is_some_and(achart_host::NodeLink::is_recording)
            });
            return Ok(object([
                ("step", step),
                ("nodes", Json::Array(nodes.into_iter().map(node).collect())),
            ]));
        }
        let id = args
            .node_id("node")?
            .ok_or_else(|| bad_request("node is missing"))?;
        if op == "record.start" {
            self.start_capture(id)?;
            return Ok(object([("step", step), ("node", node(id))]));
        }
        if current != Some(id) {
            return Err(error(
                ErrorKind::NotFound,
                "no channel recording for this node",
            ));
        }
        let link = self.node_link(id).ok_or_else(missing)?;
        let result = link.stop_recording();
        let received = link.received_licence();
        let dev = self.dev.as_mut().ok_or_else(closed)?;
        dev.recordings.current = None;
        let recording = result.map_err(|why| record_error(&why))?;
        check_export(self.graph.read_licence(id), received)?;
        let bytes = recording.encode().map_err(|why| match why {
            RecordingEncodeError::ExportForbidden => record_error(&RecordError::ExportForbidden),
            RecordingEncodeError::TooLarge | RecordingEncodeError::NotANodeRole => {
                error(ErrorKind::Failed, &why.to_string())
            }
        })?;
        if bytes.len() > MAX_RECORDING_BYTES.saturating_sub(dev.recordings.bytes) {
            return Err(record_error(&RecordError::TooLarge));
        }
        let path = write_recording(&dev.folder, &bytes)
            .map_err(|why| error(ErrorKind::Failed, &why.to_string()))?;
        dev.recordings.files += 1;
        dev.recordings.bytes += bytes.len();
        Ok(object([
            ("step", step),
            ("node", node(id)),
            ("path", text(&path.display().to_string())),
        ]))
    }

    fn start_capture(&mut self, id: NodeId) -> Result<(), ErrorAnswer> {
        let dev = self.dev.as_ref().ok_or_else(closed)?;
        let description = self.graph.description(id).ok_or_else(missing)?;
        let loaded = self.plugin_of_kind(&description.kind).ok_or_else(missing)?;
        if is_sensitive(&loaded.manifest) {
            return Err(error(
                ErrorKind::Refused,
                "a plugin that asks for orders or secrets cannot be recorded",
            ));
        }
        if !self.is_tools_node(dev, &loaded.manifest.id, id)
            && !settings_visible(&description.settings, loaded.schema.as_ref())
        {
            return Err(error(
                ErrorKind::Refused,
                "the recording would expose private settings",
            ));
        }
        if dev.recordings.current().is_some_and(|other| {
            self.node_link(other)
                .is_some_and(achart_host::NodeLink::is_recording)
        }) {
            return Err(record_error(&RecordError::AlreadyRecording));
        }
        if dev.recordings.files >= MAX_FILES {
            return Err(error(
                ErrorKind::Failed,
                "the channel has reached its recording file limit",
            ));
        }
        let linked = self
            .links
            .get(&id)
            .filter(|entry| entry.is_alive())
            .ok_or_else(missing)?;
        let licence = self
            .graph
            .read_licence(id)
            .ok_or_else(|| record_error(&RecordError::UnknownLicence))?;
        let ports = self.graph.outputs(id).ok_or_else(missing)?;
        let outputs = (0..ports.len())
            .map(|port| self.graph.output(id.output(port)).cloned())
            .collect();
        let config = RecordConfig::new(description.clone())
            .with_read_licence(licence)
            .with_initial_outputs(outputs)
            .with_byte_limit(MAX_RECORDING_BYTES.saturating_sub(dev.recordings.bytes));
        linked
            .link
            .start_recording(config)
            .map_err(|why| record_error(&why))?;
        self.dev.as_mut().ok_or_else(closed)?.recordings.current =
            Some((id, Weak::clone(&linked.alive)));
        Ok(())
    }
}

/// Refuses export unless the graph and the messages the node received both allow it.
/// A bus message or service answer can tighten the licence after the last recorded step.
fn check_export(read: Option<Licence>, received: Licence) -> Result<(), ErrorAnswer> {
    if received.export == LicenceRule::Forbidden
        || read.is_none_or(|licence| licence.export == LicenceRule::Forbidden)
    {
        return Err(record_error(&RecordError::ExportForbidden));
    }
    Ok(())
}

fn closed() -> ErrorAnswer {
    error(ErrorKind::Failed, "the channel closed")
}

fn missing() -> ErrorAnswer {
    error(ErrorKind::NotFound, "no live plugin node with that id")
}

fn record_error(why: &RecordError) -> ErrorAnswer {
    let kind = match why {
        RecordError::ExportForbidden | RecordError::UnknownLicence => ErrorKind::Licence,
        RecordError::AlreadyRecording => ErrorKind::Busy,
        RecordError::NotRecording | RecordError::NotANode | RecordError::NodeNotInitialized => {
            ErrorKind::NotFound
        }
        RecordError::TooLarge
        | RecordError::TooManyInitHostCalls
        | RecordError::SettingsMismatch
        | RecordError::OutputPortCountMismatch { .. } => ErrorKind::Failed,
    };
    error(kind, &why.to_string())
}

#[cfg(test)]
mod tests {
    use super::{ErrorKind, Licence, LicenceRule, check_export};

    #[test]
    fn recording_export_needs_permission_from_both_licences() {
        let local = Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        };
        let restricted = Licence {
            export: LicenceRule::Forbidden,
            redistribute: LicenceRule::Allowed,
        };
        check_export(Some(local), local).unwrap();
        for (case, read, received) in [
            ("unknown graph licence", None, local),
            ("restricted graph input", Some(restricted), local),
            ("restricted message", Some(local), restricted),
        ] {
            assert_eq!(
                check_export(read, received).unwrap_err().kind,
                ErrorKind::Licence,
                "{case}"
            );
        }
    }
}
