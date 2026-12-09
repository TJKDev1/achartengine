//! The host calls of services (ADR 0046): a call to one, serving one, and answering a request.

use alloc::vec::Vec;

use super::{CALL_SERVICE, HostRequest, SERVE, check_fields};
use crate::read::Reader;
use crate::write::Writer;
use crate::{CallValue, DecodeError, TooLarge};

/// A request another plugin sent to a service the plugin serves, the value of each result of
/// a [`HostRequest::Serve`](crate::HostRequest::Serve) call (ADR 0046).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceRequest {
    /// The id the plugin answers it with, in
    /// [`HostRequest::Respond`](crate::HostRequest::Respond). The host numbers each node's
    /// requests from 0.
    pub id: u64,
    /// The request, bytes in the layout the service's contract defines.
    pub request: Vec<u8>,
}

impl CallValue for ServiceRequest {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        writer.array(2);
        writer.uint(self.id);
        writer.bin_len(self.request.len());
        writer.raw(&self.request);
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(2, "a service request: an array of 2")?;
        let id = reader.uint("a request's id: an integer")?;
        let request = reader.bin("a request: a bin")?.to_vec();
        reader.end()?;
        Ok(Self { id, request })
    }
}

pub(super) fn write_call_service(writer: &mut Writer, tag: u64, service: &str, request: &[u8]) {
    writer.array(3);
    writer.uint(tag);
    writer.str(service);
    writer.bin_len(request.len());
    writer.raw(request);
}

pub(super) fn write_serve(writer: &mut Writer, tag: u64, service: &str) {
    writer.array(2);
    writer.uint(tag);
    writer.str(service);
}

pub(super) fn write_respond(writer: &mut Writer, tag: u64, request: u64, response: &[u8]) {
    writer.array(3);
    writer.uint(tag);
    writer.uint(request);
    writer.bin_len(response.len());
    writer.raw(response);
}

/// Reads the service host call with tag `tag` and `fields` fields, after its tag.
pub(super) fn read<'a>(
    reader: &mut Reader<'a>,
    tag: u64,
    fields: usize,
) -> Result<HostRequest<'a>, DecodeError> {
    match tag {
        CALL_SERVICE => {
            check_fields(fields, 3, "a service call: an array of 3")?;
            Ok(HostRequest::CallService {
                service: reader.str("a service: a str")?,
                request: reader.bin("a request: a bin")?,
            })
        }
        SERVE => {
            check_fields(fields, 2, "a serve call: an array of 2")?;
            Ok(HostRequest::Serve {
                service: reader.str("a service: a str")?,
            })
        }
        // RESPOND, the only other tag `HostRequest::read` passes.
        _ => {
            check_fields(fields, 3, "a respond call: an array of 3")?;
            Ok(HostRequest::Respond {
                request: reader.uint("a request's id: an integer")?,
                response: reader.bin("a response: a bin")?,
            })
        }
    }
}
