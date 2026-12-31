//! Bounded DNS-over-HTTPS queries to an operator-configured resolver.

use std::time::Duration;

use hickory_proto::{
    op::{Message, MessageType, OpCode, Query, ResponseCode},
    rr::{Name, RData, RecordType},
};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use url::Url;

use super::{DomainDns, OrganizationError};

const DNS_MIME: &str = "application/dns-message";

pub struct Doh {
    endpoint: Url,
    client: reqwest::Client,
}

impl Doh {
    pub fn new(endpoint: Url) -> Result<Self, OrganizationError> {
        if endpoint.scheme() != "https"
            || endpoint.domain().is_none()
            || endpoint.port_or_known_default() != Some(443)
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(OrganizationError::Configuration);
        }
        let client = crate::http_client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(6))
            .build()
            .map_err(|_| OrganizationError::Configuration)?;
        Ok(Self { endpoint, client })
    }
}

impl DomainDns for Doh {
    async fn txt(&self, label: &str) -> Result<Vec<Vec<u8>>, OrganizationError> {
        let name = Name::from_ascii(label).map_err(|_| OrganizationError::Request)?;
        let query = Query::query(name.clone(), RecordType::TXT);
        let mut message = Message::new(0, MessageType::Query, OpCode::Query);
        message.metadata.recursion_desired = true;
        message.add_query(query.clone());
        let body = message.to_vec().map_err(|_| OrganizationError::Resolver)?;
        let response = self
            .client
            .post(self.endpoint.clone())
            .header(CONTENT_TYPE, DNS_MIME)
            .header(ACCEPT, DNS_MIME)
            .body(body)
            .send()
            .await
            .map_err(|_| OrganizationError::Resolver)?;
        if !response.status().is_success()
            || response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|mode| mode.to_str().ok())
                != Some(DNS_MIME)
        {
            return Err(OrganizationError::Resolver);
        }
        let response = crate::provider::read_bounded(response)
            .await
            .map_err(|_| OrganizationError::Resolver)?;
        answers(&response, &query)
    }
}

fn answers(bytes: &[u8], query: &Query) -> Result<Vec<Vec<u8>>, OrganizationError> {
    if bytes.len() > 65_535 {
        return Err(OrganizationError::Resolver);
    }
    let reply = Message::from_vec(bytes).map_err(|_| OrganizationError::Resolver)?;
    if reply.id != 0
        || reply.message_type != MessageType::Response
        || reply.op_code != OpCode::Query
        || reply.truncation
        || reply.queries.as_slice() != std::slice::from_ref(query)
    {
        return Err(OrganizationError::Resolver);
    }
    match reply.response_code {
        ResponseCode::NXDomain => return Ok(Vec::new()),
        ResponseCode::NoError => {}
        _ => return Err(OrganizationError::Resolver),
    }
    Ok(reply
        .answers
        .iter()
        .filter_map(|record| {
            if &record.name != query.name() || record.dns_class != query.query_class() {
                return None;
            }
            if let RData::TXT(value) = &record.data {
                let length: usize = value.txt_data.iter().map(|part| part.len()).sum();
                if length <= 512 {
                    return Some(
                        value
                            .txt_data
                            .iter()
                            .flat_map(|part| part.iter().copied())
                            .collect(),
                    );
                }
            }
            None
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hickory_proto::rr::{Record, rdata::TXT};

    #[test]
    fn dns_answers_are_bound_to_the_requested_txt_owner() {
        let name = Name::from_ascii("_cas.example.net.").unwrap();
        let query = Query::query(name.clone(), RecordType::TXT);
        let mut reply = Message::response(0, OpCode::Query);
        reply.add_query(query.clone());
        reply.add_answer(Record::from_rdata(
            Name::from_ascii("other.example.net.").unwrap(),
            30,
            RData::TXT(TXT::try_new([b"other".as_slice()].into_iter()).unwrap()),
        ));
        reply.add_answer(Record::from_rdata(
            name,
            30,
            RData::TXT(TXT::try_new([b"cas-".as_slice(), b"proof"].into_iter()).unwrap()),
        ));
        assert_eq!(
            answers(&reply.to_vec().unwrap(), &query).unwrap(),
            vec![b"cas-proof".to_vec()]
        );
        let wrong = Query::query(
            Name::from_ascii("_cas.wrong.example.net.").unwrap(),
            RecordType::TXT,
        );
        assert_eq!(
            answers(&reply.to_vec().unwrap(), &wrong),
            Err(OrganizationError::Resolver)
        );
        reply.metadata.response_code = ResponseCode::ServFail;
        assert_eq!(
            answers(&reply.to_vec().unwrap(), &query),
            Err(OrganizationError::Resolver)
        );
    }
}
