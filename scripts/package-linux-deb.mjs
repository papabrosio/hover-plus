// Package Hover+ as a .deb for Kubuntu 26.04 (KDE Plasma, Wayland, x86_64).
//
//   node scripts/package-linux-deb.mjs             build release binary, then package
//   node scripts/package-linux-deb.mjs --check     validate templates only, build nothing
//   node scripts/package-linux-deb.mjs --fixture [--out <dir>]
//                                                  package a tiny fixture binary (NOT a release)
//   node scripts/package-linux-deb.mjs --binary <path> [--out <dir>] [--stage-dir <dir>]
//   node scripts/package-linux-deb.mjs --no-build  package src-rust/target/release/reflexdesk
//
// The .deb is the supported Linux package (no FUSE, no AppImage). The binary
// keeps its upstream name, reflexdesk; the package is hover-plus.
//
// Frontend assets: tauri.conf.json sets frontendDist to ../dist and
// beforeBuildCommand to `npm run build`, and Tauri embeds dist/ into the
// binary when the custom-protocol feature is on. So the .deb ships only the
// binary, a desktop entry, an icon and docs. Nothing from public/ is copied
// into the package; public/ is the source that `npm run build` turns into
// dist/ before cargo embeds it. A plain `cargo build` without
// custom-protocol would look for a dev server instead, so the build below
// always enables it.
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

export const PACKAGE_NAME = 'hover-plus'
export const BINARY_NAME = 'reflexdesk'
export const ARCHITECTURE = 'amd64'

// Runtime libraries for Kubuntu 26.04. The gtk3 alternative covers the t64
// rename (libgtk-3-0t64 on 24.04 and later, libgtk-3-0 before it).
// at-spi2-core, pipewire and xdg-desktop-portal back the KDE Wayland
// portal + AT-SPI desktop adapter. The KDE portal backend itself is a
// Recommends so the package still installs on non-KDE desktops, where
// desktop control stays unavailable instead of failing to install.
export const DEPENDS = [
  'libwebkit2gtk-4.1-0',
  'libgtk-3-0t64 | libgtk-3-0',
  'libayatana-appindicator3-1',
  'librsvg2-2',
  'xdg-utils',
  'at-spi2-core',
  'pipewire',
  'xdg-desktop-portal',
]
export const RECOMMENDS = ['xdg-desktop-portal-kde', 'libsecret-tools']

// 0.8.10 -> 0.8.10+hoverplus1. Bump the suffix for packaging-only rebuilds
// of the same upstream version; drop it when package.json moves past the
// upstream release this fork is based on.
export function debVersion(packageVersion) {
  if (!/^\d+\.\d+\.\d+$/.test(packageVersion))
    throw new Error(`package.json version "${packageVersion}" is not x.y.z; set the .deb version by hand`)
  return `${packageVersion}+hoverplus1`
}

export function desktopEntry() {
  return `[Desktop Entry]
Type=Application
Name=Hover+
GenericName=Desktop assistant
Comment=Control your desktop by voice or text, with a safety check before each action
Exec=${BINARY_NAME}
Icon=${PACKAGE_NAME}
Terminal=false
Categories=Utility;Accessibility;
Keywords=assistant;desktop;voice;accessibility;
StartupWMClass=${BINARY_NAME}
`
}

export function controlFile(version, { fixture = false } = {}) {
  const note = fixture
    ? ' .\n This is a fixture build with a placeholder binary, made only to test\n the packaging. It is not a release and does not run Hover+.'
    : ''
  return `Package: ${PACKAGE_NAME}
Version: ${version}
Architecture: ${ARCHITECTURE}
Maintainer: Hover+ contributors
Section: utils
Priority: optional
Depends: ${DEPENDS.join(', ')}
Recommends: ${RECOMMENDS.join(', ')}
Homepage: https://github.com/promptadvisers/hover
Description: Hover+ desktop assistant for KDE Plasma on Wayland
 Hover+ is a fork of Hover (promptadvisers/hover, MIT) that adds Linux
 desktop control through the KDE Wayland portal and AT-SPI, built-in
 Kilo free-first models, and wallet-optional session keys. The binary
 keeps its upstream name, ${BINARY_NAME}. Text-only use is the
 recommended default on Linux; voice depends on WebKitGTK audio support
 and is not verified there.${note}
`
}

// Maintainer scripts are system-wide only: they refresh the system desktop
// and icon caches and touch nothing in any user's home directory. A locked
// or missing KDE Wallet must never affect installation.
export function maintainerScripts() {
  const refresh = `#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
exit 0
`
  return { postinst: refresh, postrm: refresh }
}

export function assertTemplatesSane() {
  const entry = desktopEntry()
  for (const line of ['Terminal=false', `Exec=${BINARY_NAME}`, `Icon=${PACKAGE_NAME}`, 'Categories='])
    if (!entry.includes(line)) throw new Error(`desktop entry is missing ${line}`)
  if (entry.includes('Terminal=true')) throw new Error('desktop entry must not open a terminal')
  for (const [name, script] of Object.entries(maintainerScripts())) {
    if (/\$HOME|\/home\/|~/.test(script))
      throw new Error(`${name} must be system-wide only, with no home-directory logic`)
    if (!script.startsWith('#!/bin/sh')) throw new Error(`${name} needs a /bin/sh shebang`)
  }
  const control = controlFile(debVersion('0.0.0'))
  for (const dep of ['libwebkit2gtk-4.1-0', 'at-spi2-core', 'pipewire', 'xdg-desktop-portal'])
    if (!control.includes(dep)) throw new Error(`control file is missing dependency ${dep}`)
}

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')

export function packageVersion() {
  return JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')).version
}

// Stage the package tree. Returns the staging directory.
export function stagePackage({ binaryPath, stageDir, version, fixture = false }) {
  assertTemplatesSane()
  if (!existsSync(binaryPath)) throw new Error(`binary not found: ${binaryPath}`)
  const icon = join(root, 'src-rust', 'icons', 'icon.png')
  if (!existsSync(icon)) throw new Error(`icon not found: ${icon}`)

  const binDir = join(stageDir, 'usr', 'bin')
  const appDir = join(stageDir, 'usr', 'share', 'applications')
  const iconDir = join(stageDir, 'usr', 'share', 'icons', 'hicolor', '512x512', 'apps')
  const docDir = join(stageDir, 'usr', 'share', 'doc', PACKAGE_NAME)
  const debianDir = join(stageDir, 'DEBIAN')
  for (const dir of [binDir, appDir, iconDir, docDir, debianDir]) mkdirSync(dir, { recursive: true })
  // dpkg-deb rejects a DEBIAN directory outside 0755-0775, and a tight
  // umask (0077, 0007) would also make the installed tree unreadable.
  for (const dir of [
    stageDir,
    join(stageDir, 'usr'),
    binDir,
    join(stageDir, 'usr', 'share'),
    appDir,
    join(stageDir, 'usr', 'share', 'icons'),
    join(stageDir, 'usr', 'share', 'icons', 'hicolor'),
    join(stageDir, 'usr', 'share', 'icons', 'hicolor', '512x512'),
    iconDir,
    join(stageDir, 'usr', 'share', 'doc'),
    docDir,
    debianDir,
  ])
    chmodSync(dir, 0o755)

  copyFileSync(binaryPath, join(binDir, BINARY_NAME))
  chmodSync(join(binDir, BINARY_NAME), 0o755)
  writeFileSync(join(appDir, 'app.reflexdesk.desktop'), desktopEntry())
  copyFileSync(icon, join(iconDir, `${PACKAGE_NAME}.png`))
  copyFileSync(join(root, 'LICENSE'), join(docDir, 'copyright'))
  copyFileSync(join(root, 'docs', 'LINUX.md'), join(docDir, 'LINUX.md'))
  writeFileSync(join(debianDir, 'control'), controlFile(version, { fixture }))
  for (const file of [
    join(appDir, 'app.reflexdesk.desktop'),
    join(iconDir, `${PACKAGE_NAME}.png`),
    join(docDir, 'copyright'),
    join(docDir, 'LINUX.md'),
    join(debianDir, 'control'),
  ])
    chmodSync(file, 0o644)
  for (const [name, script] of Object.entries(maintainerScripts())) {
    writeFileSync(join(debianDir, name), script)
    chmodSync(join(debianDir, name), 0o755)
  }
  return stageDir
}

export function buildDeb({ stageDir, outDir, version, fixture = false }) {
  mkdirSync(outDir, { recursive: true })
  const fileName = `${PACKAGE_NAME}_${version}_${ARCHITECTURE}${fixture ? '-fixture' : ''}.deb`
  const debPath = join(outDir, fileName)
  execFileSync('dpkg-deb', ['--build', '--root-owner-group', stageDir, debPath], { stdio: 'inherit' })
  const digest = createHash('sha256').update(readFileSync(debPath)).digest('hex')
  const sumsPath = join(outDir, 'SHA256SUMS')
  const kept = existsSync(sumsPath)
    ? readFileSync(sumsPath, 'utf8')
        .split('\n')
        .filter((line) => line && !line.endsWith(`  ${fileName}`))
    : []
  kept.push(`${digest}  ${fileName}`)
  writeFileSync(sumsPath, kept.join('\n') + '\n')
  return { debPath, digest, sumsPath }
}

function buildReleaseBinary() {
  // Frontend first: cargo embeds dist/ (see the header note).
  execFileSync('npm', ['run', 'build'], { cwd: root, stdio: 'inherit' })
  const env = { ...process.env, PATH: `${join(homedir(), '.cargo', 'bin')}:${process.env.PATH ?? ''}` }
  execFileSync(
    'cargo',
    [
      'build',
      '--release',
      '--locked',
      '--manifest-path',
      join(root, 'src-rust', 'Cargo.toml'),
      '--bin',
      BINARY_NAME,
      '--features',
      'custom-protocol',
    ],
    { cwd: root, stdio: 'inherit', env },
  )
  return join(root, 'src-rust', 'target', 'release', BINARY_NAME)
}

function main(argv) {
  const args = [...argv]
  const take = (flag) => {
    const at = args.indexOf(flag)
    if (at === -1) return undefined
    const value = args[at + 1]
    if (!value) throw new Error(`${flag} needs a value`)
    args.splice(at, 2)
    return value
  }
  const check = args.includes('--check')
  const fixture = args.includes('--fixture')
  const noBuild = args.includes('--no-build')
  const binaryArg = take('--binary')
  const outDir = resolve(take('--out') ?? join(root, 'release'))
  const stageArg = take('--stage-dir')
  const known = ['--check', '--fixture', '--no-build']
  const unknown = args.filter((a) => !known.includes(a))
  if (unknown.length) throw new Error(`unknown arguments: ${unknown.join(' ')}`)

  const version = debVersion(packageVersion())
  assertTemplatesSane()
  if (check) {
    const icon = join(root, 'src-rust', 'icons', 'icon.png')
    if (!existsSync(icon)) throw new Error(`icon not found: ${icon}`)
    console.log(`package-linux-deb --check ok: ${PACKAGE_NAME} ${version} ${ARCHITECTURE}`)
    console.log(`Depends: ${DEPENDS.join(', ')}`)
    console.log(`Recommends: ${RECOMMENDS.join(', ')}`)
    console.log('Desktop entry Terminal=false, maintainer scripts system-wide, no home-directory logic.')
    return
  }

  let binaryPath
  let fixtureDir
  if (fixture) {
    fixtureDir = mkdtempSync(join(tmpdir(), 'hover-plus-fixture-'))
    binaryPath = join(fixtureDir, BINARY_NAME)
    writeFileSync(
      binaryPath,
      '#!/bin/sh\n# Hover+ packaging fixture. Not Hover+, not a release.\necho "hover-plus fixture binary"\n',
    )
    chmodSync(binaryPath, 0o755)
  } else if (binaryArg) {
    binaryPath = resolve(binaryArg)
  } else if (noBuild) {
    binaryPath = join(root, 'src-rust', 'target', 'release', BINARY_NAME)
  } else {
    binaryPath = buildReleaseBinary()
  }

  const stageDir = stageArg ? resolve(stageArg) : mkdtempSync(join(tmpdir(), 'hover-plus-deb-'))
  try {
    stagePackage({ binaryPath, stageDir, version, fixture })
    const { debPath, digest, sumsPath } = buildDeb({ stageDir, outDir, version, fixture })
    console.log(`${fixture ? 'Fixture .deb (not a release)' : '.deb'}: ${debPath}`)
    console.log(`SHA256: ${digest}  (also in ${sumsPath})`)
    if (stageArg) console.log(`Staging tree kept at ${stageDir}`)
  } finally {
    if (!stageArg) rmSync(stageDir, { recursive: true, force: true })
    if (fixtureDir) rmSync(fixtureDir, { recursive: true, force: true })
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2))
  } catch (error) {
    console.error(error.message)
    process.exit(1)
  }
}
