"""Stickmen settings window (Qt Widgets). Changes apply live."""
from PySide6.QtCore import Qt, QSize
from PySide6.QtGui import QIcon
from PySide6.QtWidgets import (QWidget, QVBoxLayout, QHBoxLayout, QLabel, QSlider, QSpinBox, QTabWidget,
                               QDoubleSpinBox,
                               QListWidget, QListWidgetItem, QComboBox, QPushButton, QCheckBox,
                               QFormLayout, QLineEdit)

import render
from apps import FREQS, NOTEPAD


def _note(text):
    lab = QLabel(text)
    lab.setWordWrap(True)
    lab.setEnabled(False)
    return lab


class SettingsWindow(QWidget):
    def __init__(self, app):
        super().__init__()
        self.app = app
        self.figs = []
        self._icons = {}
        self.setWindowTitle("Stickmen Settings")
        self.setWindowIcon(QIcon(render.icon_pixmap(app.colors["Orange"], 64)))
        self.resize(460, 560)
        root = QVBoxLayout(self)
        tabs = QTabWidget()
        root.addWidget(tabs)
        tabs.addTab(self._figures_tab(), "Stick figures")
        tabs.addTab(self._behavior_tab(), "Behavior")
        tabs.addTab(self._build_tab(), "Buildings")
        tabs.addTab(self._apps_tab(), "Apps && typing")

        bottom = QHBoxLayout()
        quit_btn = QPushButton("Quit Stickmen")
        quit_btn.clicked.connect(app.qapp.quit)
        close_btn = QPushButton("Close")
        close_btn.setDefault(True)
        close_btn.clicked.connect(self.close)
        bottom.addWidget(quit_btn)
        bottom.addStretch(1)
        bottom.addWidget(close_btn)
        root.addLayout(bottom)

        self._widgets = (self.count_slider, self.count_spin, self.list, self.color, self.size_slider,
                         self.spar, self.blur, self.layer, self.cursor, self.push, self.grab, self.grab_idle, self.grab_gap, self.click, self.pause,
                         self.login,
                         self.apps_on, self.ui_on, self.chat_on, self.freq, self.mode, self.app_list,
                         self.build_freq, self.build_max, self.build_list, *self.kind_boxes.values())
        app.changed.connect(self.refresh)
        self.refresh()

    # --- tabs ------------------------------------------------------------------
    def _figures_tab(self):
        app = self.app
        page = QWidget()
        lay = QVBoxLayout(page)
        row = QHBoxLayout()
        row.addWidget(QLabel("How many:"))
        self.count_slider = QSlider(Qt.Orientation.Horizontal)
        self.count_slider.setRange(0, app.max_figures)
        self.count_slider.setPageStep(1)
        self.count_spin = QSpinBox()
        self.count_spin.setRange(0, app.max_figures)
        row.addWidget(self.count_slider, 1)
        row.addWidget(self.count_spin)
        lay.addLayout(row)
        self.count_slider.valueChanged.connect(app.set_count)
        self.count_spin.valueChanged.connect(app.set_count)

        self.list = QListWidget()
        self.list.setIconSize(QSize(28, 28))
        self.list.currentRowChanged.connect(self.on_select)
        lay.addWidget(self.list, 1)

        row = QHBoxLayout()
        row.addWidget(QLabel("Color:"))
        self.color = QComboBox()
        for name, c in app.colors.items():
            self.color.addItem(self.icon(c), name)
        self.color.activated.connect(self.on_color)
        row.addWidget(self.color, 1)
        self.remove_btn = QPushButton("Remove")
        self.remove_btn.clicked.connect(self.on_remove)
        self.add_btn = QPushButton("Add one")
        self.add_btn.clicked.connect(lambda: app.set_count(len(app.stage.world.figures) + 1))
        row.addWidget(self.remove_btn)
        row.addWidget(self.add_btn)
        lay.addLayout(row)
        lay.addWidget(_note("Selecting a figure makes it wave so you can spot it."))
        return page

    def _behavior_tab(self):
        app = self.app
        page = QWidget()
        form = QFormLayout(page)
        srow = QHBoxLayout()
        self.size_slider = QSlider(Qt.Orientation.Horizontal)
        self.size_slider.setRange(app.size_range[0], app.size_range[1])
        self.size_label = QLabel()
        self.size_label.setMinimumWidth(48)
        self.size_slider.valueChanged.connect(self.on_size)
        srow.addWidget(self.size_slider, 1)
        srow.addWidget(self.size_label)
        form.addRow("Size:", srow)
        self.layer = QComboBox()
        self.layer.addItem("In front of my windows", False)
        self.layer.addItem("Behind my windows (on the desktop)", True)
        self.layer.currentIndexChanged.connect(lambda i: app.set_behind(self.layer.itemData(i)))
        form.addRow("Where they live:", self.layer)
        form.addRow(_note("Behind your windows they still walk on title bars and the taskbar, but anything "
                          "a window covers is hidden, including figures standing behind it."))
        self.spar = QComboBox()
        self.spar.addItems(list(app.fight_levels))
        self.spar.currentTextChanged.connect(app.set_fight)
        form.addRow("How often they fight:", self.spar)
        self.blur = QCheckBox("Motion blur (speed streaks, afterimages, stretching)")
        self.blur.toggled.connect(app.set_blur)
        form.addRow(self.blur)
        self.cursor = QCheckBox("Let them mess with my cursor")
        self.push = QCheckBox("My mouse pushes them (no clicking needed)")
        self.click = QCheckBox("Click-through (you can't grab them)")
        self.pause = QCheckBox("Pause and hide them")
        self.login = QCheckBox("Start on login")
        for cb, fn in ((self.cursor, app.set_cursor_fun),
                       (self.push, app.set_push), (self.click, app.set_clickthrough),
                       (self.pause, app.set_paused), (self.login, app.set_autostart)):
            cb.toggled.connect(fn)
            form.addRow(cb)
            if cb is self.push:
                form.addRow(_note("Bump into them to shove them; swipe fast to send them flying. "
                                  "You can still grab and throw them."))
                self.grab = QCheckBox("Let them grab my cursor and move it")
                self.grab.toggled.connect(app.set_cursor_grab)
                form.addRow(self.grab)
                self.grab_idle = QDoubleSpinBox()
                self.grab_idle.setRange(0.5, 120.0)
                self.grab_idle.setSingleStep(0.5)
                self.grab_idle.setDecimals(1)
                self.grab_idle.setSuffix(" s")
                self.grab_idle.valueChanged.connect(app.set_grab_idle)
                form.addRow("Only after the cursor sits still for:", self.grab_idle)
                self.grab_gap = QSpinBox()
                self.grab_gap.setRange(5, 600)
                self.grab_gap.setSingleStep(5)
                self.grab_gap.setSuffix(" s")
                self.grab_gap.valueChanged.connect(app.set_grab_gap)
                form.addRow("Rest between grabs (at least):", self.grab_gap)
                row = QHBoxLayout()
                self.grab_state = QLabel()
                self.grab_try = QPushButton("Try it now")
                self.grab_try.clicked.connect(app.try_grab_cursor)
                row.addWidget(self.grab_state, 1)
                row.addWidget(self.grab_try)
                form.addRow(row)
                form.addRow(_note("KDE asks for permission the first time. They only move the pointer "
                                  "(never click or type), only after it has sat still for the time above, "
                                  "and let go the moment you move the mouse."))
        return page

    def _build_tab(self):
        app = self.app
        page = QWidget()
        lay = QVBoxLayout(page)
        form = QFormLayout()
        self.build_freq = QComboBox()
        self.build_freq.addItems(list(app.build_levels))
        self.build_freq.currentTextChanged.connect(app.set_build)
        form.addRow("How often they build:", self.build_freq)
        self.build_max = QSpinBox()
        self.build_max.setRange(0, app.max_buildings)
        self.build_max.valueChanged.connect(app.set_max_buildings)
        form.addRow("Most buildings at once:", self.build_max)
        kinds = QHBoxLayout()
        self.kind_boxes = {}
        for k in app.struct_kinds:
            cb = QCheckBox(app.struct_names[k])
            cb.toggled.connect(lambda on, k=k: app.set_build_kind(k, on))
            self.kind_boxes[k] = cb
            kinds.addWidget(cb)
        kinds.addStretch(1)
        form.addRow("They can build:", kinds)
        lay.addLayout(form)
        lay.addWidget(_note("They build on top of the taskbar, one piece at a time, and others come to help. "
                            "Then they play in them: the house has doors, a bed, a table, an attic and "
                            "a roof; there's a tower to dive off, a slide and a swing. Buildings never "
                            "take clicks and are kept when you restart."))
        row = QHBoxLayout()
        now = QPushButton("Build something now")
        now.clicked.connect(lambda: app.build_now())
        row.addWidget(now)
        row.addStretch(1)
        lay.addLayout(row)
        self.build_list = QListWidget()
        lay.addWidget(self.build_list, 1)
        row = QHBoxLayout()
        self.tear_btn = QPushButton("Tear down")
        self.tear_btn.clicked.connect(self._tear_selected)
        tear_all = QPushButton("Tear them all down")
        tear_all.clicked.connect(lambda: app.tear_down())
        row.addWidget(self.tear_btn)
        row.addWidget(tear_all)
        row.addStretch(1)
        lay.addLayout(row)
        self.builds = []
        return page

    def _tear_selected(self):
        row = self.build_list.currentRow()
        if 0 <= row < len(self.builds):
            self.app.tear_down(self.builds[row])

    def _apps_tab(self):
        app = self.app
        ab = app.apps
        page = QWidget()
        lay = QVBoxLayout(page)
        self.apps_on = QCheckBox("Let them open apps and type")
        self.apps_on.toggled.connect(app.set_apps_enabled)
        lay.addWidget(self.apps_on)
        lay.addWidget(_note("One of them runs to the start button and stomps on it to open an app. "
                            "They only ever type into their own Stickmen Notepad, never into your "
                            "other apps."))
        self.ui_on = QCheckBox("Let them press buttons and type inside the apps they open")
        self.ui_on.toggled.connect(app.set_apps_ui)
        lay.addWidget(self.ui_on)
        lay.addWidget(_note("They read the app's buttons and text boxes, jump onto them, stomp buttons and "
                            "type into boxes. Only in apps they opened themselves, never in chat, mail, "
                            "browser or system apps, never Enter, and never buttons like Send, Delete, "
                            "Save, Buy or Log out."))
        self.chat_on = QCheckBox("Allow chat apps (Discord, Slack, Signal…)")
        self.chat_on.toggled.connect(app.set_apps_chat)
        lay.addWidget(self.chat_on)
        lay.addWidget(_note("In chat apps they only type a draft into the message box. They never press "
                            "Enter or Send and don't click anything else, so nothing is sent unless you "
                            "send it. They can only see inside a chat app that was started with "
                            "accessibility on (they do that when they open it themselves)."))
        form = QFormLayout()
        self.freq = QComboBox()
        self.freq.addItems(list(FREQS))
        self.freq.currentTextChanged.connect(app.set_apps_freq)
        form.addRow("How often:", self.freq)
        self.mode = QComboBox()
        self.mode.addItem("Whitelist: only the checked apps", "whitelist")
        self.mode.addItem("Blacklist: any app except the checked ones", "blacklist")
        self.mode.currentIndexChanged.connect(lambda i: app.set_apps_mode(self.mode.itemData(i)))
        form.addRow("Which apps:", self.mode)
        row = QHBoxLayout()
        self.search = QLineEdit()
        self.search.setPlaceholderText("Search apps…")
        self.search.setClearButtonEnabled(True)
        self.search.textChanged.connect(self._filter)
        self.try_btn = QPushButton("Try it now")
        self.try_btn.setToolTip("Make one of them open an app right away")
        self.try_btn.clicked.connect(app.try_apps)
        form.addRow("", self.try_btn)
        rescan = QPushButton("Rescan")
        rescan.clicked.connect(self._rescan)
        lay.addLayout(form)
        row.addWidget(self.search, 1)
        row.addWidget(rescan)
        lay.addLayout(row)
        self.list_hint = QLabel()
        lay.addWidget(self.list_hint)
        self.app_list = QListWidget()
        self.app_list.setIconSize(QSize(22, 22))
        self.app_list.itemChanged.connect(self._app_toggled)
        lay.addWidget(self.app_list, 1)
        self._fill_apps()
        self._apps_widgets = (self.freq, self.mode, self.search, rescan, self.app_list)
        return page

    # --- helpers ---------------------------------------------------------------
    def icon(self, color):
        if color not in self._icons:
            self._icons[color] = QIcon(render.icon_pixmap(color, 48))
        return self._icons[color]

    def _fill_apps(self):
        self.app_list.blockSignals(True)
        self.app_list.clear()
        for a in self.app.apps.apps:
            if a.id == NOTEPAD:
                ic = self.icon(self.app.colors["Orange"])
            elif a.icon.startswith("/"):
                ic = QIcon(a.icon)
            else:
                ic = QIcon.fromTheme(a.icon)
            it = QListWidgetItem(ic, a.name)
            it.setData(Qt.ItemDataRole.UserRole, a.id)
            it.setToolTip(a.id)
            it.setFlags(it.flags() | Qt.ItemFlag.ItemIsUserCheckable)
            self.app_list.addItem(it)
        self.app_list.blockSignals(False)
        self._filter(self.search.text())

    def _filter(self, text):
        text = text.strip().lower()
        for i in range(self.app_list.count()):
            it = self.app_list.item(i)
            it.setHidden(bool(text) and text not in it.text().lower()
                         and text not in it.data(Qt.ItemDataRole.UserRole).lower())

    def _rescan(self):
        self.app.apps.rescan()
        self._fill_apps()
        self.refresh()

    def _app_toggled(self, item):
        self.app.set_app_checked(item.data(Qt.ItemDataRole.UserRole),
                                 item.checkState() == Qt.CheckState.Checked)

    def current_fig(self):
        row = self.list.currentRow()
        return self.figs[row] if 0 <= row < len(self.figs) else None

    # --- state -> widgets ------------------------------------------------------
    def refresh(self):
        a, w, ab = self.app, self.app.stage.world, self.app.apps
        for x in self._widgets:
            x.blockSignals(True)
        try:
            n = len(w.figures)
            self.count_slider.setValue(n)
            self.count_spin.setValue(n)
            sel = self.current_fig()
            self.figs = list(w.figures)
            self.list.clear()
            seen = {}
            for f in self.figs:
                seen[f.name] = seen.get(f.name, 0) + 1
                label = f.name if seen[f.name] == 1 else f"{f.name} {seen[f.name]}"
                self.list.addItem(QListWidgetItem(self.icon(f.color), label))
            if sel in self.figs:
                self.list.setCurrentRow(self.figs.index(sel))
            elif self.figs:
                self.list.setCurrentRow(0)
            self._sync_selection()
            self.add_btn.setEnabled(n < a.max_figures)
            self.size_slider.setValue(a.size_px)
            self.size_label.setText(f"{a.size_px} px")
            self.spar.setCurrentText(w.fight)
            self.blur.setChecked(w.blur)
            self.cursor.setChecked(w.cursor_fun)
            self.push.setChecked(w.push)
            self.grab.setChecked(w.grab_enabled)
            self.grab_idle.setValue(w.grab_idle)
            self.grab_idle.setEnabled(w.grab_enabled)
            self.grab_gap.setValue(int(round(w.grab_gap)))
            self.grab_gap.setEnabled(w.grab_enabled)
            st = a.cursor_ctl.state
            self.grab_state.setText({"ready": "Permission: granted", "asking": "Waiting for KDE's permission…",
                                     "denied": "Permission was declined", "error": "Couldn't get permission",
                                     "off": "Off"}.get(st, st))
            self.grab_try.setEnabled(st == "ready")
            self.click.setChecked(a.stage.clickthrough)
            self.layer.setCurrentIndex(1 if a.stage.behind else 0)
            self.pause.setChecked(a.stage.paused)
            self.login.setChecked(a.autostart_enabled())

            self.build_freq.setCurrentText(w.build)
            self.build_max.setValue(w.max_buildings)
            for k, cb in self.kind_boxes.items():
                cb.setChecked(k in w.build_kinds)
            row = self.build_list.currentRow()
            self.builds = [s for s in w.structures if s.alive]
            self.build_list.clear()
            for s in self.builds:
                state = "" if s.done else f" (building, {int(s.fraction() * 100)}%)"
                self.build_list.addItem(QListWidgetItem(self.icon(s.color), a.struct_names[s.kind] + state))
            if 0 <= row < len(self.builds):
                self.build_list.setCurrentRow(row)
            self.tear_btn.setEnabled(bool(self.builds))

            self.apps_on.setChecked(ab.enabled)
            self.ui_on.setChecked(ab.ui)
            self.ui_on.setEnabled(ab.enabled)
            self.chat_on.setChecked(ab.chat)
            self.chat_on.setEnabled(ab.enabled and ab.ui)
            self.freq.setCurrentText(ab.freq)
            self.mode.setCurrentIndex(max(0, self.mode.findData(ab.mode)))
            for x in self._apps_widgets:
                x.setEnabled(ab.enabled)
            self.list_hint.setText("Checked apps are <b>allowed</b>:" if ab.mode == "whitelist"
                                   else "Checked apps are <b>blocked</b> (games, system tools and "
                                        "terminals start out blocked):")
            for i in range(self.app_list.count()):
                it = self.app_list.item(i)
                on = ab.is_checked(it.data(Qt.ItemDataRole.UserRole))
                it.setCheckState(Qt.CheckState.Checked if on else Qt.CheckState.Unchecked)
        finally:
            for x in self._widgets:
                x.blockSignals(False)

    def _sync_selection(self):
        f = self.current_fig()
        self.remove_btn.setEnabled(f is not None)
        self.color.setEnabled(f is not None)
        self.color.blockSignals(True)
        self.color.setCurrentIndex(self.color.findText(f.name) if f is not None else -1)
        self.color.blockSignals(False)

    # --- widgets -> state ------------------------------------------------------
    def on_select(self, row):
        self._sync_selection()
        f = self.current_fig()
        if f is not None:
            f.command("wave")

    def on_color(self, index):
        f = self.current_fig()
        if f is not None:
            self.app.recolor(f, self.color.itemText(index))

    def on_remove(self):
        f = self.current_fig()
        if f is not None:
            self.app.remove_figure(f)

    def on_size(self, px):
        self.size_label.setText(f"{px} px")
        self.app.set_size_px(px)
