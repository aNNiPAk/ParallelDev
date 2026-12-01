use super::*;
use reqwest::{
    StatusCode, Url,
    blocking::{Client, Response},
    redirect::Policy,
};
use std::io::Read;

#[derive(Debug)]
pub struct Miss;
impl std::fmt::Display for Miss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("No matching GitLab build artifact for this commit")
    }
}
impl std::error::Error for Miss {}

#[derive(Serialize, Deserialize)]
pub struct Config {
    pub server: String,
    pub project: u64,
    pub job: String,
}

impl Config {
    fn base(&self) -> PrepResult<Url> {
        let url = Url::parse(&self.server)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || self.project == 0
            || self.job.trim().is_empty()
        {
            return Err("Expected HTTPS GitLab URL, numeric project ID and job name".into());
        }
        Ok(url)
    }
    fn credential(&self) -> PrepResult<keyring::Entry> {
        Ok(keyring::Entry::new(
            "ParallelDev/GitLab",
            &format!(
                "{}/{}",
                self.base()?.as_str().trim_end_matches('/'),
                self.project
            ),
        )?)
    }
}

fn path(repo: &Path) -> PrepResult<PathBuf> {
    Ok(crate::settings::default_path()?
        .with_file_name("GitLab")
        .join(format!("{}.json", id(&repo.canonicalize()?))))
}
pub fn namespace(repo: &Path) -> PrepResult<String> {
    let json = fs::read(path(repo)?)
        .map_err(|e| format!("Run parallel-dev-cache configure for this repository: {e}"))?;
    Ok(hash(&json))
}
pub fn configure(repo: &Path, config: Config) -> PrepResult<()> {
    let entry = config.credential()?;
    if std::env::var("PARALLELDEV_GITLAB_TOKEN").is_err() {
        let token = rpassword::prompt_password("GitLab read_api token: ")?;
        if token.trim().is_empty() {
            return Err("Token is empty".into());
        }
        entry.set_password(&token)?;
    }
    let file = path(repo)?;
    let dir = file.parent().ok_or("Missing config directory")?;
    fs::create_dir_all(dir)?;
    let temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(temp.as_file(), &config)?;
    temp.persist(file)?;
    Ok(())
}
#[derive(Deserialize)]
struct Pipeline {
    id: u64,
    sha: String,
}
#[derive(Deserialize)]
struct Job {
    id: u64,
    name: String,
    status: String,
    artifacts_file: Option<serde_json::Value>,
}

fn success(response: Response) -> PrepResult<Response> {
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(format!(
            "GitLab HTTP {} (check server, project and token permissions)",
            response.status()
        )
        .into())
    }
}
pub fn download(repo: &Path, head: &str, output: &mut fs::File) -> PrepResult<()> {
    let config: Config = serde_json::from_slice(
        &fs::read(path(repo)?)
            .map_err(|e| format!("Run parallel-dev-cache configure for this repository: {e}"))?,
    )?;
    let base = config.base()?;
    let api = format!(
        "{}/api/v4/projects/{}",
        base.as_str().trim_end_matches('/'),
        config.project
    );
    let token = match std::env::var("PARALLELDEV_GITLAB_TOKEN") {
        Ok(t) => t,
        Err(_) => config.credential()?.get_password()?,
    };
    download_job(&api, &config.job, head, &token, output)
}

fn download_job(
    api: &str,
    name: &str,
    head: &str,
    token: &str,
    output: &mut fs::File,
) -> PrepResult<()> {
    let client = Client::builder()
        .redirect(Policy::none())
        .timeout(std::time::Duration::from_secs(180))
        .build()?;
    let get = |url: String| client.get(url).header("PRIVATE-TOKEN", token);
    for page in 1u32.. {
        let pipelines: Vec<Pipeline> = success(
            get(format!(
                "{api}/pipelines?sha={head}&status=success&per_page=100&page={page}"
            ))
            .send()?,
        )?
        .json()?;
        for pipeline in pipelines.iter().filter(|p| p.sha == head) {
            for n in 1u32.. {
                let jobs: Vec<Job> = success(
                    get(format!(
                        "{api}/pipelines/{}/jobs?per_page=100&page={n}",
                        pipeline.id
                    ))
                    .send()?,
                )?
                .json()?;
                for job in jobs.iter().filter(|j| {
                    j.name == name && j.status == "success" && j.artifacts_file.is_some()
                }) {
                    let mut r = get(format!("{api}/jobs/{}/artifacts", job.id)).send()?;
                    if r.status() == StatusCode::NOT_FOUND {
                        continue;
                    }
                    for _ in 0..5 {
                        if !r.status().is_redirection() {
                            break;
                        }
                        let dest = r.url().join(
                            r.headers()
                                .get("location")
                                .ok_or("Missing artifact redirect URL")?
                                .to_str()?,
                        )?;
                        if dest.scheme() != "https" {
                            return Err("Expected HTTPS artifact redirect".into());
                        }
                        r = client.get(dest).send().map_err(|e| e.without_url())?;
                    }
                    let limit = 1024u64.pow(3);
                    if io::copy(&mut success(r)?.take(limit + 1), output)? > limit {
                        return Err("Artifact exceeds 1 GiB".into());
                    }
                    return Ok(());
                }
                if jobs.len() < 100 {
                    break;
                }
            }
        }
        if pipelines.len() < 100 {
            break;
        }
    }
    Err(Miss.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    fn serve(
        responses: Vec<(&'static str, &'static str, &'static str)>,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            for (endpoint, status, body) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with(&format!("GET {endpoint}")));
                let mut authenticated = false;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    authenticated |= line.trim().eq_ignore_ascii_case("private-token: fixture");
                }
                assert!(authenticated);
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (api, handle)
    }

    #[test]
    fn selects_matching_commit_and_successful_named_job() {
        let (api, server) = serve(vec![
            (
                "/pipelines?sha=abc&status=success",
                "200 OK",
                r#"[{"id":7,"sha":"other"},{"id":8,"sha":"abc"}]"#,
            ),
            (
                "/pipelines/8/jobs?",
                "200 OK",
                r#"[{"id":1,"name":"different","status":"success","artifacts_file":{}},{"id":2,"name":"metadata","status":"success","artifacts_file":{}}]"#,
            ),
            ("/jobs/2/artifacts ", "200 OK", "artifact"),
        ]);
        let mut file = tempfile::NamedTempFile::new().unwrap();
        download_job(&api, "metadata", "abc", "fixture", file.as_file_mut()).unwrap();
        assert_eq!(fs::read(file.path()).unwrap(), b"artifact");
        server.join().unwrap();
    }
    #[test]
    fn distinguishes_miss_from_denied_token() {
        for (status, body, missing) in [("200 OK", "[]", true), ("401 Unauthorized", "", false)] {
            let (api, server) = serve(vec![("/pipelines?", status, body)]);
            let error = download_job(
                &api,
                "metadata",
                "abc",
                "fixture",
                &mut tempfile::tempfile().unwrap(),
            )
            .unwrap_err();
            assert_eq!(error.is::<Miss>(), missing);
            server.join().unwrap();
        }
    }
}
