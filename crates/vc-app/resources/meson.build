# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors

blueprints = custom_target(
  'blueprints',
  input: files('window.blp'),
  output: 'window.ui',
  command: [blueprint_compiler, 'compile', '--output', '@OUTPUT@', '@INPUT@'],
)

app_resources = gnome.compile_resources(
  'virtual-commando',
  'virtual-commando.gresource.xml',
  source_dir: meson.current_build_dir(),
  dependencies: blueprints,
  gresource_bundle: true,
  install: true,
  install_dir: pkgdatadir,
)
