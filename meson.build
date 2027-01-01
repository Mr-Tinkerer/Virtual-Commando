# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors

project(
  'virtual-commando',
  version: '0.2.0',
  license: 'GPL-3.0-or-later',
  meson_version: '>= 1.7',
)

app_id = 'io.github.Mr_Tinkerer.VirtualCommando'
bindir = get_option('prefix') / get_option('bindir')
datadir = get_option('prefix') / get_option('datadir')
helperdir = get_option('prefix') / get_option('libexecdir') / 'virtual-commando'
localedir = get_option('prefix') / get_option('localedir')
pkgdatadir = datadir / 'virtual-commando'

gnome = import('gnome')
i18n = import('i18n')

# Minimum versions come from Debian 13 (doc 04, section 10.1).
dependency('gtk4', version: '>= 4.18')
dependency('gtksourceview-5', version: '>= 5.16')
dependency('libadwaita-1', version: '>= 1.7')
dependency('libusb-1.0')
dependency('libvirt', version: '>= 11.3')
dependency('gbm')
dependency('spice-client-glib-2.0', version: '>= 0.42')

# What libmks (Beta) and the libdex inside of it need.
libmks_option = get_option('libmks')
has_libmks = true
foreach name, version : {
  'gtk4': '>= 4.20',
  'gio-unix-2.0': '>= 2.87',
  'gstreamer-1.0': '>= 1.24',
  'gstreamer-app-1.0': '>= 1.24',
  'pixman-1': '>= 0.42',
  'vte-2.91-gtk4': '>= 0.76',
}
  found = dependency(name, version: version, required: libmks_option).found()
  has_libmks = has_libmks and found
endforeach
summary('libmks (Beta)', has_libmks, bool_yn: true)

cargo = find_program('cargo', version: '>= 1.92')
blueprint_compiler = find_program('blueprint-compiler', version: '>= 0.16')

subdir('crates/vc-app/resources')
subdir('data')
subdir('po')

# Distro packages use the 'plain' build type, so only 'debug' means unoptimised.
cargo_profile = get_option('buildtype') == 'debug' ? 'dev' : 'release'

custom_target(
  'virtual-commando',
  output: 'virtual-commando',
  command: [
    find_program('build-aux/cargo-build.sh'),
    cargo,
    meson.project_source_root(),
    meson.project_build_root() / 'cargo-target',
    cargo_profile,
    '@OUTPUT@',
    # Where to build it, or nothing.
    has_libmks ? meson.project_build_root() / 'libmks' : '',
  ],
  env: {
    'VC_HELPER_DIR': helperdir,
    'VC_LOCALE_DIR': localedir,
    'VC_PKG_DATA_DIR': pkgdatadir,
  },
  # Cargo decides what is out of date.
  build_always_stale: true,
  build_by_default: true,
  console: true,
  install: true,
  install_dir: bindir,
)

meson.add_devenv({'VIRTUAL_COMMANDO_RESOURCES': app_resources.full_path()})
meson.add_dist_script('build-aux/dist-vendor.sh')
meson.add_install_script('build-aux/reload-polkit.sh', skip_if_destdir: true)

gnome.post_install(
  glib_compile_schemas: true,
  gtk_update_icon_cache: true,
  update_desktop_database: true,
  update_mime_database: true,
)
