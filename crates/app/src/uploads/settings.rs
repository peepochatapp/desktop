use std::sync::LazyLock;

use regex::{Captures, Regex};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::Url;

static SHAREX_JSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\{json:([^{}]*(?:\{[^{}]*\}[^{}]*)*)\}").expect("valid ShareX pattern")
});
static SHAREX_LEGACY_JSON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\$json:([^$]*)\$").expect("valid legacy ShareX pattern"));
static SHAREX_INDEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(\d+)\]").expect("valid index pattern"));
static SHAREX_FUNCTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\{[a-z]+:[^{}]*\}|\$[a-z]+(?::[^$]*)?\$")
        .expect("valid ShareX function pattern")
});

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UploaderSettings {
    pub enabled: bool,
    pub request_url: String,
    pub form_field: String,
    pub headers: String,
    pub link: String,
    pub deletion_link: String,
}

impl std::fmt::Debug for UploaderSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UploaderSettings")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

pub struct Endpoint {
    pub url: Url,
    pub form_field: String,
    pub headers: HeaderMap,
    pub link: String,
    pub deletion_link: String,
}

impl UploaderSettings {
    pub fn is_blank(&self) -> bool {
        [
            &self.request_url,
            &self.form_field,
            &self.headers,
            &self.link,
            &self.deletion_link,
        ]
        .iter()
        .all(|value| value.trim().is_empty())
    }

    pub fn endpoint(&self) -> Result<Endpoint, String> {
        if !self.enabled {
            return Err("The file uploader is turned off.".into());
        }
        if self.request_url.trim().is_empty() {
            return Err("Add a request URL in Settings > File Uploader first.".into());
        }
        let form_field = self.form_field.trim();
        if form_field.is_empty() {
            return Err("Add a form field in Settings > File Uploader first.".into());
        }
        check_form_field(form_field)?;
        Ok(Endpoint {
            url: parse_request_url(&self.request_url)?,
            form_field: form_field.to_owned(),
            headers: parse_headers(&self.headers)?,
            link: self.link.trim().to_owned(),
            deletion_link: self.deletion_link.trim().to_owned(),
        })
    }

    pub fn request_url_error(&self) -> Option<String> {
        (!self.request_url.trim().is_empty())
            .then(|| parse_request_url(&self.request_url).err())
            .flatten()
    }

    pub fn form_field_error(&self) -> Option<String> {
        check_form_field(self.form_field.trim()).err()
    }

    pub fn headers_error(&self) -> Option<String> {
        parse_headers(&self.headers).err()
    }

    pub fn export(&self) -> String {
        let mut config = json!({
            "Version": "1.0.0",
            "Name": "Peepochat File Uploader",
            "RequestMethod": "POST",
            "RequestURL": self.request_url.trim(),
            "Body": "MultipartFormData",
            "FileFormName": self.form_field.trim(),
            "URL": self.link.trim(),
            "DeletionURL": self.deletion_link.trim(),
        });
        let headers: Map<String, Value> = header_lines(&self.headers)
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_owned(), value.trim().into()))
            .collect();
        if !headers.is_empty() {
            config["Headers"] = Value::Object(headers);
        }
        format!("{config:#}")
    }

    pub fn import(payload: &str) -> Result<Self, String> {
        let config: Value = serde_json::from_str(payload.trim())
            .map_err(|_| "The clipboard doesn't contain uploader settings.".to_owned())?;
        let text = |key: &str| config.get(key).and_then(Value::as_str);
        let request_url = text("RequestURL")
            .filter(|url| !url.trim().is_empty())
            .ok_or("These settings don't have a request URL.")?;
        let form_field = text("FileFormName")
            .filter(|field| !field.trim().is_empty())
            .ok_or("These settings don't have a form field for the file.")?
            .trim();
        check_form_field(form_field)?;
        if text("RequestMethod").is_some_and(|method| !method.eq_ignore_ascii_case("post")) {
            return Err("Only uploaders that use POST requests are supported.".into());
        }
        if text("Body").is_some_and(|body| !body.eq_ignore_ascii_case("multipartformdata")) {
            return Err("Only uploaders that use multipart form data are supported.".into());
        }
        let has_entries = |key: &str| {
            config
                .get(key)
                .and_then(Value::as_object)
                .is_some_and(|entries| !entries.is_empty())
        };
        if has_entries("Arguments") {
            return Err("Uploaders that need extra form fields aren't supported.".into());
        }
        let mut url = parse_request_url(request_url)?;
        let mut request_url = request_url.trim().to_owned();
        if has_entries("Parameters") {
            for (name, value) in config["Parameters"].as_object().into_iter().flatten() {
                url.query_pairs_mut()
                    .append_pair(name, &import_value(name, value)?);
            }
            request_url = url.to_string();
        }
        let headers = config
            .get("Headers")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(name, value)| {
                let value = import_value(name, value)?;
                if name.contains([';', ':']) || value.contains(';') {
                    return Err(format!(
                        "The {name} header uses a character that isn't supported here."
                    ));
                }
                Ok(format!("{name}: {value}"))
            })
            .collect::<Result<Vec<_>, _>>()?
            .join("; ");
        parse_headers(&headers)?;
        Ok(Self {
            enabled: true,
            request_url,
            form_field: form_field.to_owned(),
            headers,
            link: import_template(text("URL").unwrap_or_default())?,
            deletion_link: import_template(text("DeletionURL").unwrap_or_default())?,
        })
    }
}

fn parse_request_url(value: &str) -> Result<Url, String> {
    Url::parse(value.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or_else(|| "The request URL must start with https:// or http://.".into())
}

fn check_form_field(form_field: &str) -> Result<(), String> {
    if form_field.contains(|c: char| c.is_control() || matches!(c, '"' | '\\')) {
        return Err("The form field can't contain quotes or backslashes.".into());
    }
    Ok(())
}

fn import_value(name: &str, value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(_) | Value::Bool(_) => Ok(value.to_string()),
        _ => Err(format!("The value of {name} isn't supported.")),
    }
}

fn header_lines(headers: &str) -> impl Iterator<Item = &str> {
    headers
        .split(';')
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

fn parse_headers(headers: &str) -> Result<HeaderMap, String> {
    let mut parsed = HeaderMap::new();
    for line in header_lines(headers) {
        let (name, mut value) = line
            .split_once(':')
            .and_then(|(name, value)| {
                Some((
                    HeaderName::from_bytes(name.trim().as_bytes()).ok()?,
                    HeaderValue::from_str(value.trim()).ok()?,
                ))
            })
            .ok_or("Write extra headers as \"Name: value\", separated by semicolons.")?;
        if matches!(
            name.as_str(),
            "content-type" | "content-length" | "transfer-encoding" | "host"
        ) {
            continue;
        }
        value.set_sensitive(true);
        parsed.insert(name, value);
    }
    Ok(parsed)
}

fn import_template(template: &str) -> Result<String, String> {
    let template = template.trim();
    if matches!(
        template.to_ascii_lowercase().as_str(),
        "{response}" | "$response$"
    ) {
        return Ok(String::new());
    }
    let convert = |captures: &Captures| {
        let path = captures[1].rsplit('|').next().unwrap_or_default().trim();
        let path = SHAREX_INDEX.replace_all(path, ".$1");
        format!("{{{}}}", path.trim_start_matches('.'))
    };
    let converted = SHAREX_JSON.replace_all(template, convert);
    let converted = SHAREX_LEGACY_JSON.replace_all(&converted, convert);
    if let Some(function) = SHAREX_FUNCTION.find(&converted) {
        return Err(format!("{} isn't supported in links.", function.as_str()));
    }
    Ok(converted.into_owned())
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn configured() -> UploaderSettings {
        UploaderSettings {
            enabled: true,
            request_url: "https://host.test/upload".into(),
            form_field: "file".into(),
            headers: "Authorization: Basic abc:def ; X-Next: value".into(),
            link: "{link}{ext}".into(),
            deletion_link: "{delete}".into(),
        }
    }

    #[test]
    fn endpoint_requires_a_complete_configuration() {
        assert!(configured().endpoint().is_ok());
        for change in [
            |settings: &mut UploaderSettings| settings.enabled = false,
            |settings: &mut UploaderSettings| settings.request_url.clear(),
            |settings: &mut UploaderSettings| settings.request_url = "ftp://host.test".into(),
            |settings: &mut UploaderSettings| settings.form_field.clear(),
            |settings: &mut UploaderSettings| settings.form_field = "a\"b".into(),
            |settings: &mut UploaderSettings| settings.headers = "no separator".into(),
        ] {
            let mut settings = configured();
            change(&mut settings);
            assert!(settings.endpoint().is_err());
        }
    }

    #[test]
    fn headers_keep_colons_in_values_and_never_replace_the_multipart_type() {
        let headers =
            parse_headers("Authorization: Basic abc:def ; X-Next: value; Content-Type: a/b;")
                .unwrap();
        assert_eq!(headers.len(), 2);
        assert_eq!(headers["authorization"], "Basic abc:def");
        assert_eq!(headers["x-next"], "value");
        assert!(!format!("{headers:?}").contains("abc"));
    }

    #[test]
    fn exported_settings_can_be_imported_again() {
        let mut settings = configured();
        let imported = UploaderSettings::import(&settings.export()).unwrap();
        settings.headers = "Authorization: Basic abc:def; X-Next: value".into();
        assert_eq!(imported, settings);
    }

    #[test]
    fn sharex_links_are_converted_to_property_paths() {
        for (sharex, expected) in [
            ("{json:data.link}", "{data.link}"),
            (
                "https://host.test/{json:files[0].id}.{json:files[0].ext}",
                "https://host.test/{files.0.id}.{files.0.ext}",
            ),
            ("{json:{response}|files[1].url}", "{files.1.url}"),
            ("$json:data.link$", "{data.link}"),
            ("{response}", ""),
            ("{url}", "{url}"),
            ("", ""),
        ] {
            assert_eq!(import_template(sharex).unwrap(), expected, "{sharex}");
        }
        assert!(import_template("{regex:1}").is_err());
        assert!(import_template("https://host.test/$response$").is_err());
    }

    #[test]
    fn importing_rejects_uploaders_that_would_not_work() {
        let import = |change: fn(&mut Value)| {
            let mut config: Value = serde_json::from_str(&configured().export()).unwrap();
            change(&mut config);
            UploaderSettings::import(&config.to_string())
        };
        assert!(import(|config| config["RequestMethod"] = "PUT".into()).is_err());
        assert!(import(|config| config["Body"] = "Binary".into()).is_err());
        assert!(import(|config| config["Arguments"] = json!({"type": "file"})).is_err());
        assert!(import(|config| config["RequestURL"] = "".into()).is_err());
        assert!(import(|config| config["FileFormName"] = Value::Null).is_err());
        assert!(import(|config| config["FileFormName"] = "a\"b".into()).is_err());
        assert!(import(|config| config["Headers"] = json!({"Cookie": "a=1; b=2"})).is_err());
        assert!(import(|config| config["Headers"] = json!({"X-A": ["1"]})).is_err());
        assert_eq!(
            import(|config| config["Headers"] = json!({"X-A": 1}))
                .unwrap()
                .headers,
            "X-A: 1"
        );
        assert!(UploaderSettings::import("hello").is_err());
        assert_eq!(
            import(|config| config["Parameters"] = json!({"key": "a b"}))
                .unwrap()
                .request_url,
            "https://host.test/upload?key=a+b"
        );
    }
}
