# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors

blueprint_names = [
  'action-tile',
  'autostart-group',
  'console-page',
  'first-run',
  'graph-card',
  'hardware-editor',
  'host-card',
  'job-row',
  'jobs-card',
  'library-page',
  'main-view',
  'meter',
  'network-editor',
  'notes-group',
  'performance',
  'preferences',
  'rename-dialog',
  'sidebar-row',
  'sidebar',
  'vm-card',
  'vm-details',
  'vm-page',
  'xml-view',
]

# The real files, so that a changed blueprint also rebuilds the bundle.
blueprint_files = []
ui_files = []
foreach name : blueprint_names
  blueprint_files += files(name + '.blp')
  ui_files += name + '.ui'
endforeach

blueprints = custom_target(
  'blueprints',
  input: blueprint_files,
  output: ui_files,
  command: [
    blueprint_compiler,
    'batch-compile',
    '@OUTDIR@',
    '@CURRENT_SOURCE_DIR@',
    '@INPUT@',
  ],
)

app_resources = gnome.compile_resources(
  'virtual-commando',
  'virtual-commando.gresource.xml',
  source_dir: [
    meson.current_build_dir(),
    meson.current_source_dir(),
    meson.project_source_root() / 'data/icons/hicolor/scalable/apps',
  ],
  dependencies: blueprints,
  gresource_bundle: true,
  install: true,
  install_dir: pkgdatadir,
)
