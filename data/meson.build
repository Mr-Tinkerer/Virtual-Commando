# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors

desktop_file = i18n.merge_file(
  input: app_id + '.desktop.in',
  output: app_id + '.desktop',
  type: 'desktop',
  po_dir: '../po',
  install: true,
  install_dir: datadir / 'applications',
)

metainfo_file = i18n.merge_file(
  input: app_id + '.metainfo.xml.in',
  output: app_id + '.metainfo.xml',
  po_dir: '../po',
  install: true,
  install_dir: datadir / 'metainfo',
)

configure_file(
  input: app_id + '.service.in',
  output: app_id + '.service',
  configuration: {'bindir': bindir},
  install: true,
  install_dir: datadir / 'dbus-1' / 'services',
)

# The text in the password dialog, and what may run after it.
policy_template = configure_file(
  input: app_id + '.policy.in.in',
  output: app_id + '.policy.in',
  configuration: {'helperdir': helperdir},
)
policy_file = i18n.merge_file(
  input: policy_template,
  output: app_id + '.policy',
  po_dir: '../po',
  data_dirs: meson.current_source_dir() / 'gettext',
  install: true,
  install_dir: datadir / 'polkit-1' / 'actions',
)
install_data(
  '../crates/vc-libvirt/src/rename_files.sh',
  rename: 'rename-files',
  install_dir: helperdir,
  install_mode: 'rwxr-xr-x',
)
install_data(
  '../crates/vc-libvirt/src/read_qemu_log.sh',
  rename: 'read-qemu-log',
  install_dir: helperdir,
  install_mode: 'rwxr-xr-x',
)

install_data(app_id + '.gschema.xml', install_dir: datadir / 'glib-2.0' / 'schemas')
install_data(app_id + '.mime.xml', rename: app_id + '.xml', install_dir: datadir / 'mime' / 'packages')
install_subdir('icons/hicolor', install_dir: datadir / 'icons')

# Lets `meson devenv` find the schema without installing it.
gnome.compile_schemas(depend_files: files(app_id + '.gschema.xml'))

test('desktop file', find_program('desktop-file-validate'), args: desktop_file)

appstreamcli = find_program('appstreamcli', required: false)
if appstreamcli.found()
  test('metainfo', appstreamcli, args: ['validate', '--no-net', '--explain', metainfo_file])
endif

glib_compile_schemas = find_program('glib-compile-schemas', required: false)
if glib_compile_schemas.found()
  test('settings schema', glib_compile_schemas, args: ['--strict', '--dry-run', meson.current_source_dir()])
endif
