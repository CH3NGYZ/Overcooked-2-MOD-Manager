import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import test from 'node:test'
import { readText, sourceFiles } from './helpers/source-scan.mjs'

const root = resolve('src-tauri/src/releases')
const read = path => readText(resolve(root, path))
const owners = {
  assets: ['asset_matches', 'select_install_asset'],
  client: ['build_client', 'build_download_client'],
  error: ['release_error_kind'],
  fetch: ['cached_releases_with_expiry', 'cached_releases_with_pages_limit', 'resolve_release_route', 'fetch_release_snapshot_with_limit', 'fetch_releases_from_targets_with_expiry', 'fetch_repository_default_branch'],
  gitcode_webapi: ['into_release_json', 'into_asset_json'],
  projection: ['parse_release_json', 'filter_channel'],
  transport: ['api_target_kind', 'repository_api_targets', 'fetch_api_with_retries', 'fetch_release_api_with_retries', 'fetch_api_json'],
  version: ['parse_version', 'compare_release_versions', 'is_strict_semver', 'is_prerelease_version', 'suffix_identifiers', 'split_alpha_numeric', 'compare_prerelease_parts'],
}

test('Release root exports real domain owners without forwarding or replacement monoliths', () => {
  const entry = read('../releases.rs')
  assert.doesNotMatch(entry, /\b(?:fn|struct|enum|impl)\s/)
  const files = sourceFiles(root, ['.rs']).map(path => [path, readText(path)])
  const coordinates = read('../providers/coordinates.rs')
  for (const name of ['repository_coordinates', 'repository_homepage', 'repository_release_api_url', 'repository_release_api_url_page', 'repository_file_url', 'repository_file_name', 'release_asset_reference', 'repository_cache_key']) {
    assert.match(coordinates, new RegExp(`\\bfn ${name}\\(`))
    for (const [, text] of files) assert.doesNotMatch(text, new RegExp(`\\bfn ${name}\\(`))
  }
  assert.match(entry, /pub\(crate\) use crate::providers::/)
  for (const [module, names] of Object.entries(owners)) {
    assert.match(entry, new RegExp(`mod ${module};`))
    for (const name of names) {
      const definition = new RegExp(`\\bfn\\s+${name}\\s*(?:<[^>]*>)?\\s*\\(`, 'g')
      const found = files.flatMap(([path, text]) => [...text.matchAll(definition)].map(() => path))
      assert.deepEqual(found, [resolve(root, `${module}.rs`)], name)
    }
  }
  for (const [path, text] of files) {
    assert.ok(text.trimEnd().split('\n').length < 1000, `${path} is a replacement monolith`)
    assert.doesNotMatch(text, /crate::commands::|#\[tauri::command\]/, path)
  }
  assert.equal(files.reduce((count, [, text]) => count + [...text.matchAll(/\bstruct ApiTestServer\b/g)].length, 0), 1)
  assert.match(read('test_support.rs'), /stream\.set_nonblocking\(false\)\.unwrap\(\);/)
  assert.match(read('transport/test_support.rs'), /pub async fn fetch_release_api\(/)
  assert.match(read('test_support.rs'), /set_read_timeout\(Some\(FIXTURE_IO_TIMEOUT\)\)/)
})

test('Release domains keep credential isolation, shared fetch and distinct version projections', () => {
  const transport = read('transport.rs')
  assert.match(transport, /Step::Official => targets\.push\(\(official\.to_string\(\), token, None\)\)/)
  assert.match(transport, /proxy_urls\(\s*&\[proxy\.legacy_entry\(\)\],\s*official,\s*false,\s*None,?\s*\)[\s\S]*?\.map\(\|url\| \(url, None, Some\(id\.clone\(\)\)\)\)/)
  assert.match(transport, /api_clients\(&parsed, proxy_id\)\.await/)
  assert.doesNotMatch(transport, /\bapi_proxies\b|\bofficial_api_only\b/)
  assert.match(transport, /crate::providers::api_request\(client, url, provider, token\)/)
  assert.match(read('../providers/authentication.rs'), /is_official_gitee_api_url\(url\)/)
  assert.match(read('client.rs'), /\.referer\(false\)/)
  assert.match(transport, /ReleaseError::Json\(e\.without_url\(\)\.to_string\(\)\)/)
  assert.match(read('error.rs'), /Self::Http\(error\.without_url\(\)\.to_string\(\)\)/)
  assert.match(transport, /let attempts = target\.attempts/)
  assert.match(transport, /attempts: REPOSITORY_API_ATTEMPTS/)
  assert.match(transport, /fn with_listing_page[\s\S]*?self\.attempts = 1;/)
  assert.match(transport, /for attempt in 0\.\.attempts/)
  assert.match(transport, /fn gitcode_web\([\s\S]*?web: true,[\s\S]*?Self::new\(url, &Provider::Gitcode, None\)/)
  assert.match(read('gitcode_webapi.rs'), /\.redirect\(Policy::none\(\)\)/)
  assert.match(transport, /Err\(error\)\s+if error\.should_advance_network_path\(\) =>/)
  assert.match(transport, /send_api_read\(provider\.clone\(\), target\.kind\)/)
  const fetch = read('fetch.rs')
  assert.match(fetch, /fetch_releases_from_targets_with_expiry\(/)
  assert.match(fetch, /fetch_default_branch_from_targets\([\s\S]*?cache_seconds/)
  assert.match(fetch, /collect_release_window\(\s*page_size,\s*max_release,/)
  assert.match(fetch, /candidates\s*\.by_ref\(\)\s*\.take\(max_parallelism\)/)
  assert.match(fetch, /drop\(in_flight\)/)
  assert.match(fetch, /release_route_cache_key\(repo, &official, &targets\)/)
  assert.match(fetch, /release_route_cache_key\(&tag_repository, &tags_official, &tag_targets\)/)
  assert.match(fetch, /write!\(key, ":limit=\{limit\}"\)/)
  const pagination = read('pagination.rs')
  assert.match(pagination, /RELEASE_PAGE_SIZE: u32 = 100/)
  assert.match(pagination, /let \(items, received, page_expires_at\) = fetch\(page\).await\?/)
  assert.match(transport, /pub\(super\) release_perpage: u32/)
  assert.match(pagination, /received < page_size as usize/)
  assert.doesNotMatch(fetch, /filter_channel\(/)
  for (const file of ['fetch.rs', 'assets.rs']) {
    assert.match(read(file), /!crate::community::is_source_archive\(\s*&repo.provider,\s*repo.source_id.as_deref\(\),\s*&release\.tag_name,\s*&asset\.name,?\s*\)/)
  }
  const projection = read('projection.rs')
  assert.match(projection, /let api_prerelease = item\.get\("prerelease"\)\.and_then\(Value::as_bool\)/)
  assert.match(projection, /resolve_prerelease\(api_prerelease, false, Some\(&tag\)\)/)
  assert.match(read('version.rs'), /api\.unwrap_or_else\(\|\| legacy \|\| version\.is_some_and\(is_prerelease_version\)\)/)
  assert.match(projection, /version: parse_version\(&tag\)\.map/)
  assert.match(projection, /sort_by_cached_key\(\|release\|\s*\{\s*let version = SegmentVersion::parse\(&release\.tag_name\)/)
  assert.match(projection, /release\.version\.as_deref\(\)\.and_then\(SegmentVersion::parse\)/)
  assert.match(read('version.rs'), /Some\(SegmentVersion::parse\(remote\)\?\.cmp\(&SegmentVersion::parse\(local\)\?\)\)/)
  assert.match(read('../mods/status.rs'), /crate::releases::compare_release_versions\(&release\.tag_name, local\)/)
  assert.match(read('../map_sources/releases.rs'), /crate::releases::cached_releases_with_pages\(/)
  assert.match(read('../map_sources/release_tags.rs'), /crate::releases::cached_releases_with_pages\(/)
  assert.match(read('../mods/repository_releases.rs'), /releases::cached_releases_with_pages_limit\(/)
  assert.match(read('../repository_readme.rs'), /releases::fetch_repository_default_branch\(/)
})


test('generic repository reads and map adapters do not construct MOD installation models', () => {
  for (const file of ['fetch.rs', 'transport.rs', 'assets.rs']) {
    assert.match(read(file), /RepositoryRequest/)
    assert.doesNotMatch(read(file), /ModRepositoryConfig|install_target|plugin_guid/)
  }
  for (const file of ['../map_sources/releases.rs', '../map_sources/release_tags.rs', '../map_sources/transport.rs']) {
    assert.match(read(file), /RepositoryRequest/)
    assert.doesNotMatch(read(file), /ModRepositoryConfig|ModRepositoryExport|mod_repository_from_export/)
  }
  const models = read('../models/mod_repositories.rs')
  assert.match(models, /pub struct ModRepositoryConfig/)
  assert.match(models, /pub plugin_guid: String/)
  assert.match(models, /pub install_target: String/)
  assert.doesNotMatch(read('../models/repositories.rs'), /pub struct ModRepositoryConfig|pub plugin_guid:/)
})

test('API and download clients use configured durations without a total asset timeout', () => {
  const client = read('client.rs')
  const [api, download] = client.split('pub(crate) fn download_client_builder(')
  assert.match(api, /pub fn build_client\(timeout: Duration\)/)
  assert.match(api, /\.timeout\(timeout\)/)
  assert.match(api, /\.connect_timeout\(timeout\)/)
  assert.match(download, /^first_byte_timeout: Duration\)/)
  assert.match(download, /\.connect_timeout\(first_byte_timeout\)/)
  assert.doesNotMatch(download, /\.timeout\(/)
  assert.match(download, /\.read_timeout\(Duration::from_secs\(120\)\)/)
  assert.match(download, /pub fn build_download_client[^\n]*\{\s*download_client_builder\(first_byte_timeout\)/)
  assert.match(read('../download/preferred_ip/transfer.rs'), /releases::download_client_builder\(FIRST_BYTE_LIMIT\)/)
  assert.doesNotMatch(client, /REQUEST_START_TIMEOUT|connection_timeout/)
  assert.doesNotMatch(read('transport.rs'), /API_REQUEST_TIMEOUT|\.timeout\(/)
  for (const path of ['../mods/repository_download.rs', '../level_sets/staging.rs']) {
    const source = read(path)
    assert.match(source, /releases::build_download_client\(config\.network\.first_byte_timeout\(\)\)/, path)
    assert.match(source, /release_download::download\(\s*&client,/, path)
    assert.doesNotMatch(source, /config\.network\.timeout_seconds/, path)
  }
  assert.match(read('../archive/release_download.rs'), /download_with_budget\([^)]*Some\(network\.first_byte_timeout\(\)\),\s*budget,/)
  assert.match(read('../repository_readme.rs'), /releases::build_client\(config\.network\.api_timeout\(\)\)/)
  const manifest = read('../app_update/manifest.rs')
  assert.match(manifest, /MANIFEST_TIMEOUT: Duration = Duration::from_secs\(10\)/)
  assert.match(manifest, /crate::dns::system_client_builder\(\)\s*\.timeout\(MANIFEST_TIMEOUT\)\s*\.connect_timeout\(MANIFEST_TIMEOUT\)/)
  assert.match(manifest, /sleep_until\(deadline\) => Err\("update\.checkTimeout"\.into\(\)\)/)
  assert.doesNotMatch(manifest, /api_timeout\(/)
})

test('MOD and map download commands consume cached versions without Release API fallbacks', () => {
  for (const file of ['../mods/repository_download.rs', '../commands/map_install.rs']) {
    const command = read(file)
    assert.match(command, /releases::select_cached_release\(/)
    assert.doesNotMatch(command, /fetch_releases|cached_releases\(|fetch_map_release_data|refresh_(?:map|repository)_releases|\.release_cache\b/)
  }
  for (const file of ['../mod_preview/commands.rs', '../mods/install.rs', '../direct_mod.rs']) {
    assert.doesNotMatch(read(file), /fetch_releases|cached_releases\(|fetch_map_release_data|refresh_(?:map|repository)_releases/)
  }
  assert.match(read('../commands/maps.rs'), /fetch_map_release_pages\(/)
  assert.match(read('../commands/maps.rs'), /on_update: tauri::ipc::Channel<MapReleaseProgress>/)
  assert.match(read('../mods/repository_releases.rs'), /releases::cached_releases_with_pages_limit\(/)
  assert.match(read('../commands/map_install.rs'), /select_map_stage_asset\(map, release, asset_name\.as_deref\(\)\)/)
})
