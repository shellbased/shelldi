use std::str::FromStr;

use worker::*;

use crate::{
    board_config::BoardConfig, repositories::bbs_repository::BbsRepository,
    response::Ch5ResponsesFormatter,
};

pub struct DatRoutingThreadInfo<'a> {
    pub board_conf: &'a BoardConfig<'a>,
    pub thread_id: &'a str,
}

pub async fn route_dat(
    req: &Request,
    thread_info: DatRoutingThreadInfo<'_>,
    ua: &Option<String>,
    repo: &BbsRepository<'_>,
    env: &Env,
    _host: String,
) -> Result<Response> {
    let range = req.headers().get("Range").ok().flatten();
    let if_modified_since = req.headers().get("If-Modified-Since").ok().flatten();

    let Ok(thread) = repo
        .get_thread(thread_info.board_conf.board_id, thread_info.thread_id)
        .await
    else {
        return Response::error("internal server error - get thread", 500);
    };

    let Some(thread) = thread else {
        if let Ok(Some(dat)) =
            crate::kako::get_kako_dat(env, repo, thread_info.board_conf, thread_info.thread_id)
                .await
        {
            let Ok(mut resp) = Response::from_bytes(dat) else {
                return Response::error("internal server error - kako dat", 500);
            };
            let _ = resp.headers_mut().delete("Content-Type");
            let _ = resp.headers_mut().append("Content-Type", "text/plain");
            let _ = resp.headers_mut().append("Cache-Control", "s-maxage=3600");
            return Ok(resp);
        }

        let tid = thread_info.thread_id;
        if tid.len() == 10 && tid.bytes().all(|c| c.is_ascii_digit()) {
            let Ok(url) = Url::from_str(&format!(
                "https://{}/{}/kako/{}/{}/{}.dat",
                _host,
                thread_info.board_conf.board_key,
                &tid[0..4],
                &tid[0..5],
                tid
            )) else {
                return Response::error("Not found - dat", 404);
            };
            return Response::redirect(url);
        }
        return Response::error("Not found - dat", 404);
    };
    let last_modified_ts = thread.last_modified.parse::<i64>().unwrap_or(0);
    if let Some(since) = if_modified_since.as_deref().and_then(parse_if_modified_since) {
        if since >= last_modified_ts {
            return not_modified();
        }
    }

    let responses = match repo
        .get_responses(
            thread_info.board_conf.board_id,
            thread_info.thread_id,
            thread.modulo as usize,
        )
        .await
    {
        Ok(o) => o,
        Err(e) => return Response::error(format!("internal server error - {e}"), 500),
    };

    let body = responses.format_responses(&thread.title, &thread_info.board_conf.default_name);
    let sjis_body = encoding_rs::SHIFT_JIS.encode(&body).0.into_owned();

    let last_modified = http_date(last_modified_ts);
    let cache_control = if thread.active == 0 {
        "s-maxage=3600"
    } else {
        "s-maxage=1"
    };

    let Ok(mut resp) = Response::from_bytes(sjis_body.clone()) else {
        return Response::error("internal server error - converting sjis", 500);
    };
    let _ = resp.headers_mut().delete("Content-Type");
    let _ = resp.headers_mut().append("Content-Type", "text/plain");
    let _ = resp.headers_mut().append("Accept-Ranges", "bytes");
    let _ = resp.headers_mut().append("Cache-Control", cache_control);
    if let Some(lm) = &last_modified {
        let _ = resp.headers_mut().append("Last-Modified", lm);
    }

    if let Ok(copy) = resp.cloned() {
        if copy.status_code() == 200 {
            let _ = Cache::default().put(req, copy).await;
        }
    }

    match (range, ua) {
        (Some(range), Some(ua)) if !ua.contains("Xeno") => {
            match ranged_response(&sjis_body, &range, last_modified.as_deref(), cache_control)? {
                Some(ranged) => Ok(ranged),
                None => Ok(resp),
            }
        }
        _ => Ok(resp),
    }
}

fn not_modified() -> Result<Response> {
    Response::empty().map(|mut r| {
        let _ = r.headers_mut().append("Cache-Control", "s-maxage=1");
        r.with_status(304)
    })
}

pub fn http_date(ts: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

fn parse_if_modified_since(v: &str) -> Option<i64> {
    if let Ok(d) = chrono::DateTime::parse_from_rfc2822(v.trim()) {
        return Some(d.timestamp());
    }
    chrono::NaiveDateTime::parse_from_str(v.trim(), "%Y/%m/%d %H:%M:%S")
        .ok()
        .map(|d| d.and_utc().timestamp() - 32400)
}

fn ranged_response(
    body: &[u8],
    range: &str,
    last_modified: Option<&str>,
    cache_control: &str,
) -> Result<Option<Response>> {
    let Some(spec) = range.split('=').nth(1) else {
        return Ok(None);
    };
    let Some(start) = spec.split('-').next().and_then(|x| x.parse::<usize>().ok()) else {
        return Response::error("Bad request", 400).map(Some);
    };
    let total = body.len();
    let part = if start < total {
        body[start..].to_vec()
    } else {
        Vec::new()
    };
    let has_body = !part.is_empty();
    let mut resp = Response::from_bytes(part)?;
    let _ = resp.headers_mut().delete("Content-Type");
    let _ = resp.headers_mut().append("Content-Type", "text/plain");
    let _ = resp.headers_mut().append("Accept-Ranges", "bytes");
    let _ = resp.headers_mut().append("Cache-Control", cache_control);
    if has_body {
        let _ = resp
            .headers_mut()
            .append("Content-Range", &format!("bytes {}-{}/{}", start, total - 1, total));
    }
    if let Some(lm) = last_modified {
        let _ = resp.headers_mut().append("Last-Modified", lm);
    }
    Ok(Some(resp.with_status(206)))
}

pub async fn respond_from_cached(
    req: &Request,
    ua: &Option<String>,
    mut cached: Response,
) -> Result<Response> {
    let range = req.headers().get("Range").ok().flatten();
    let since = req
        .headers()
        .get("If-Modified-Since")
        .ok()
        .flatten()
        .as_deref()
        .and_then(parse_if_modified_since);
    let ua = ua.clone();
    {
        if cached.status_code() != 200 {
            return Ok(cached);
        }
        let last_modified = cached.headers().get("Last-Modified").ok().flatten();
        if let (Some(since), Some(lm)) = (since, last_modified.as_deref()) {
            if let Ok(d) = chrono::DateTime::parse_from_rfc2822(lm) {
                if since >= d.timestamp() {
                    return not_modified();
                }
            }
        }
        match (range, ua) {
            (Some(range), Some(ua)) if !ua.contains("Xeno") => {
                let body = cached.bytes().await?;
                let cache_control = cached
                    .headers()
                    .get("Cache-Control")
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "s-maxage=1".to_string());
                match ranged_response(&body, &range, last_modified.as_deref(), &cache_control)? {
                    Some(r) => Ok(r),
                    None => Response::from_bytes(body),
                }
            }
            _ => Ok(cached),
        }
    }
}
