// Packaging templates for the Hover+ .deb. These tests validate the
// desktop entry, control file and maintainer scripts, and stage a fixture
// package, without building the Tauri binary.
import test from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import {
  DEPENDS,
  RECOMMENDS,
  assertTemplatesSane,
  buildDeb,
  controlFile,
  debVersion,
  desktopEntry,
  maintainerScripts,
  stagePackage,
} from './package-linux-deb.mjs'

test('desktop entry launches the binary without a terminal', () => {
  const entry = desktopEntry()
  assert.match(entry, /^Terminal=false$/m)
  assert.doesNotMatch(entry, /Terminal=true/)
  assert.match(entry, /^Exec=reflexdesk$/m)
  assert.match(entry, /^Icon=hover-plus$/m)
  assert.match(entry, /^Categories=Utility;Accessibility;$/m)
  assert.match(entry, /^Name=Hover\+$/m)
})

test('control file names the package, version and Kubuntu runtime libraries', () => {
  assert.equal(debVersion('0.8.10'), '0.8.10+hoverplus1')
  assert.throws(() => debVersion('0.8'), /not x\.y\.z/)
  const control = controlFile(debVersion('0.8.10'))
  assert.match(control, /^Package: hover-plus$/m)
  assert.match(control, /^Version: 0\.8\.10\+hoverplus1$/m)
  assert.match(control, /^Architecture: amd64$/m)
  for (const dep of [
    'libwebkit2gtk-4.1-0',
    'libgtk-3-0t64 | libgtk-3-0',
    'libayatana-appindicator3-1',
    'librsvg2-2',
    'xdg-utils',
    'at-spi2-core',
    'pipewire',
    'xdg-desktop-portal',
  ])
    assert.ok(DEPENDS.includes(dep), `DEPENDS is missing ${dep}`)
  assert.deepEqual(RECOMMENDS, ['xdg-desktop-portal-kde', 'libsecret-tools'])
  // No personal email in the package metadata.
  assert.doesNotMatch(control, /[\w.+-]+@[\w-]+\.[\w.]+/)
})

test('maintainer scripts are system-wide with no home-directory logic', () => {
  for (const [name, script] of Object.entries(maintainerScripts())) {
    assert.ok(script.startsWith('#!/bin/sh'), name)
    assert.doesNotMatch(script, /\$HOME/, name)
    assert.doesNotMatch(script, /\/home\//, name)
    assert.doesNotMatch(script, /~/, name)
    assert.match(script, /\/usr\/share\/applications/, name)
  }
  assertTemplatesSane()
})

test('fixture staging lays out binary, desktop entry, icon and DEBIAN files', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'hover-plus-test-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const binary = join(dir, 'reflexdesk')
  writeFileSync(binary, '#!/bin/sh\necho fixture\n')
  chmodSync(binary, 0o755)
  const stage = join(dir, 'stage')
  stagePackage({ binaryPath: binary, stageDir: stage, version: debVersion('0.8.10'), fixture: true })

  const staged = join(stage, 'usr', 'bin', 'reflexdesk')
  assert.ok(existsSync(staged))
  assert.equal(statSync(staged).mode & 0o777, 0o755)
  const entryPath = join(stage, 'usr', 'share', 'applications', 'app.reflexdesk.desktop')
  const entry = readFileSync(entryPath, 'utf8')
  assert.match(entry, /^Terminal=false$/m)
  assert.equal(statSync(entryPath).mode & 0o777, 0o644)
  assert.ok(
    existsSync(join(stage, 'usr', 'share', 'icons', 'hicolor', '512x512', 'apps', 'hover-plus.png')),
  )
  assert.ok(existsSync(join(stage, 'usr', 'share', 'doc', 'hover-plus', 'copyright')))
  const control = readFileSync(join(stage, 'DEBIAN', 'control'), 'utf8')
  assert.match(control, /fixture build/)
  assert.match(control, /not a release/)
  for (const name of ['postinst', 'postrm']) {
    const script = readFileSync(join(stage, 'DEBIAN', name), 'utf8')
    assert.doesNotMatch(script, /\$HOME/)
    assert.equal(statSync(join(stage, 'DEBIAN', name)).mode & 0o777, 0o755)
  }
})

test('fixture .deb builds and reads back with dpkg-deb', (t) => {
  try {
    execFileSync('dpkg-deb', ['--version'], { stdio: 'pipe' })
  } catch {
    t.skip('dpkg-deb is not available on this machine')
    return
  }
  const dir = mkdtempSync(join(tmpdir(), 'hover-plus-test-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const binary = join(dir, 'reflexdesk')
  writeFileSync(binary, '#!/bin/sh\necho fixture\n')
  chmodSync(binary, 0o755)
  const stage = join(dir, 'stage')
  const version = debVersion('0.8.10')
  stagePackage({ binaryPath: binary, stageDir: stage, version, fixture: true })
  const { debPath, digest, sumsPath } = buildDeb({ stageDir: stage, outDir: dir, version, fixture: true })

  assert.match(debPath, /hover-plus_0\.8\.10\+hoverplus1_amd64-fixture\.deb$/)
  assert.match(digest, /^[0-9a-f]{64}$/)
  assert.match(readFileSync(sumsPath, 'utf8'), new RegExp(`${digest}  hover-plus_`))

  const info = execFileSync('dpkg-deb', ['--info', debPath], { encoding: 'utf8' })
  assert.match(info, /Package: hover-plus/)
  assert.match(info, /Architecture: amd64/)
  assert.match(info, /libwebkit2gtk-4\.1-0/)
  assert.doesNotMatch(info, /\$HOME/)

  const contents = execFileSync('dpkg-deb', ['--contents', debPath], { encoding: 'utf8' })
  assert.match(contents, /\.\/usr\/bin\/reflexdesk/)
  assert.match(contents, /\.\/usr\/share\/applications\/app.reflexdesk.desktop/)
  assert.match(contents, /\.\/usr\/share\/icons\/hicolor\/512x512\/apps\/hover-plus\.png/)
})
