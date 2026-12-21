use super::*;

pub async fn fetch_release_api(
    client: &Client,
    url: &str,
    provider: &Provider,
    token: Option<&str>,
) -> Result<Vec<ReleaseInfo>, ReleaseError> {
    let target = RepositoryApiTarget::new(url, url, provider, token, None);
    let (_in_flight, response) = send_repository_api(client, &target).await?;
    let (value, _) = fetch_api_json(response, &target).await?;
    parse_release_json(&value, provider)
}
