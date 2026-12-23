import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import test from 'node:test'
import { readText, sourceFiles } from './helpers/source-scan.mjs'

const root = resolve('src-tauri/src')
const base = resolve(root, 'map_note')
const read = path => readText(resolve(root, path))
const files = sourceFiles(base, ['.rs']).map(path => [path, readText(path)])

const owners = {
  metadata: ['struct MapNoteMetadata'],
  legacy: ['fn check_tables', 'fn unpack_scope'],
  relations: ['enum RelationSpec', 'struct NoteReleaseRelations', 'fn deserialize_relation_rows', 'fn release_relation_overrides'],
  block: ['const NOTE_BLOCK_OPEN', 'const NOTE_BLOCK_CLOSE', 'struct NoteBlock', 'fn parse_release_note', 'fn strip_note_block', 'fn block_span'],
  assets: ['const VERSION_PLACEHOLDER', 'const VERSION_PATTERN', 'fn versioned_asset_rule', 'fn template_rule'],
  publish: ['fn publish_metadata_from_note', 'fn canonical_range', 'fn render_metadata_block', 'fn replace_body_keeping_block', 'fn render_release_body', 'fn render_default_relations', 'fn render_relation', 'fn toml_string'],
}

function onlyOwner(owner, declaration) {
  const pattern = new RegExp(`^\\s*(?:pub(?:\\([^)]*\\))?\\s+)?${declaration.replace(/[.*+?^${}()|[\\]\\\\]/g, '\\$&')}\\b`, 'gm')
  const found = files.flatMap(([path, source]) => [...source.matchAll(pattern)].map(() => path))
  assert.deepEqual(found, [resolve(base, `${owner}.rs`)], declaration)
}

test('Map-note root exports the real owners without retaining duplicate logic', () => {
  const entry = read('map_note.rs')
  assert.doesNotMatch(entry, /\b(?:fn|struct|enum|impl)\s/)
  for (const owner of Object.keys(owners)) assert.match(entry, new RegExp(`^mod ${owner};$`, 'm'))
  for (const [owner, declarations] of Object.entries(owners)) {
    for (const declaration of declarations) onlyOwner(owner, declaration)
  }
  assert.match(entry, /pub use metadata::MapNoteMetadata;/)
  assert.match(entry, /NOTE_BLOCK_CLOSE, NOTE_BLOCK_OPEN, NoteBlock, parse_release_note, strip_note_block/)
  assert.match(entry, /pub use assets::\{VERSION_PLACEHOLDER, versioned_asset_rule\};/)
  for (const exported of ['publish_metadata_from_note', 'render_metadata_block', 'render_release_body', 'replace_body_keeping_block']) assert.ok(entry.includes(exported), exported)
  assert.match(entry, /pub use relations::\{NoteReleaseRelations, RelationSpec\};/)
  assert.equal(files.filter(([path, source]) => path.endsWith('test_support.rs') && /\bfn body\s*\(/.test(source)).length, 1)
  for (const [path, source] of files) assert.ok(source.trimEnd().split('\n').length < 1000, path)
})

test('Map-note parser, relation rules and writer cases remain covered by their owners', () => {
  const metadata = read('map_note/metadata.rs')
  assert.doesNotMatch(metadata, /latest_(?:mapset_|info_)?version/)
  assert.match(metadata, /pub asset_versions: Vec<AssetVersionEntry>/)
  const relations = read('map_note/relations.rs')
  assert.doesNotMatch(metadata + relations, /deserialize_relation_table|push_relations|pub (?:requires|compatible|conflicts):/)
  assert.match(relations, /range\.is_any\(\)/)
  assert.match(relations, /crate::config::validate_map_relation\(relation, "oc2-map"\)/)
  const block = read('map_note/block.rs')
  assert.match(block, /legacy::check_tables\(syntax\.as_table\(\)\)/)
  assert.match(block, /legacy::unpack\(&mut table\)/)
  const legacy = read('map_note/legacy.rs')
  assert.match(legacy, /check_note_tables\(owner\)/)
  assert.match(legacy, /check_note_tables\(&current\)/)
  assert.match(block, /relation_tables::unpack\(&mut table, crate::relation_tables::MAP\)/)
  assert.match(block, /metadata\.level_set_name\.trim\(\)\.is_empty\(\)/)
  assert.match(block, /Some\(\(start, end\)\) => format!/)
  const assets = read('map_note/assets.rs')
  assert.match(assets, /template\.contains\(VERSION_PLACEHOLDER\)/)
  assert.match(assets, /regex::escape\(/)
  assert.match(assets, /pattern\.push\('\$'\)/)
  const publish = read('map_note/publish.rs')
  assert.ok(publish.indexOf('block.push_str("asset_versions = [\\n")') < publish.indexOf('for entry in &metadata.release_relations'))
  assert.match(publish, /let Some\(\(start, end\)\) = block_span\(remote\) else/)
  assert.doesNotMatch(publish, /latest_|map_relations\.|mod_relations\./)
  assert.match(publish, /parse_release_note\(block\)\?/)
  for (const scope of ['relations.default', 'relations.by_version']) assert.ok(publish.includes(`"${scope}"`))
  const tests = sourceFiles(base, ['.rs']).filter(path => path.endsWith('tests.rs')).map(path => readText(path)).join('\n')
  assert.ok([...tests.matchAll(/#\[test\]/g)].length >= 28, 'retain the migrated Rust regression tests and conflict cases')
  for (const name of [
    'tool_version_hints_do_not_create_a_version_table',
    'publish_projection_keeps_the_author_order_and_the_last_info_version',
    'legacy_keyed_and_flat_rules_project_into_the_same_models',
    'mixed_and_unknown_relation_tables_are_still_rejected',
    'rules_require_kind_and_reject_legacy_bounds_in_both_scopes',
    'an_empty_table_tail_means_unknown_instead_of_borrowing_older_versions',
    'a_bad_relation_is_skipped_instead_of_dropping_the_map',
    'conflict_location_is_normalized_and_invalid_scopes_are_skipped',
    'release_relations_override_the_relations_for_that_version',
    'replacing_the_body_keeps_the_existing_block',
    'replacing_the_body_preserves_valid_tables_verbatim',
    'editing_legacy_metadata_writes_current_format_but_a_body_only_edit_preserves_it',
    'replacing_the_body_rejects_invalid_blocks_without_rewriting_them',
    'rules_and_path_conflicts_survive_publish_round_trip',
    'the_asset_template_becomes_an_anchored_regex',
  ]) assert.match(tests, new RegExp(`fn ${name}\\s*\\(`), name)
})
