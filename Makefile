# Aster OS — этап 1: загрузчик Aster Boot и заглушка ядра (Rust, x86_64-unknown-none)

TARGET  := x86_64-unknown-none
RELEASE := target/$(TARGET)/release
BUILD   := build
QEMU    := qemu-system-x86_64

.PHONY: all image run test live clean font

all: image

# Сборка загрузчика, ядра и загрузочного образа build/aster.img
image:
	cargo build --release
	@mkdir -p $(BUILD)
	objcopy -O binary --only-section=.boot $(RELEASE)/stage1 $(BUILD)/stage1.bin
	objcopy -O binary $(RELEASE)/stage2 $(BUILD)/stage2.bin
	objcopy -O binary $(RELEASE)/aster-kernel $(BUILD)/kernel.bin
	objcopy -O binary $(RELEASE)/aster-init $(BUILD)/init.bin
	objcopy -O binary $(RELEASE)/aster-hello $(BUILD)/hello.bin
	python3 tools/mkexe.py $(BUILD)/hello.bin $(BUILD)/hello.exe
	objcopy -O binary $(RELEASE)/aster-sh $(BUILD)/sh.bin
	python3 tools/mkexe.py $(BUILD)/sh.bin $(BUILD)/sh.exe
	python3 tools/mkfs.py $(BUILD)/fs.img --file /bin/hello=$(BUILD)/hello.exe --file /bin/sh=$(BUILD)/sh.exe
	python3 tools/mkimage.py $(BUILD)/stage1.bin $(BUILD)/stage2.bin $(BUILD)/kernel.bin $(BUILD)/init.bin $(BUILD)/fs.img $(BUILD)/aster.img

# Запуск в QEMU с окном (отладочные строки S2:/K: идут в терминал)
# UI-модули GTK/SDL могут лежать локально в ~/.local/qemu-root (см. tools/qemu_gui.sh).
QEMU_MODULE_DIR ?= $(HOME)/.local/qemu-root/usr/lib/qemu
QEMU_LOCAL_LIB := $(HOME)/.local/qemu-root/usr/lib
QEMU_HAS_WINDOW := $(shell QEMU_MODULE_DIR=$(QEMU_MODULE_DIR) LD_LIBRARY_PATH=$(QEMU_LOCAL_LIB) $(QEMU) -display help 2>/dev/null | grep -qE '^(gtk|sdl|cocoa)' && echo yes || echo no)

run: image
ifeq ($(QEMU_HAS_WINDOW),yes)
	ASTER_GUI_DEBUG=stdio ./tools/qemu_gui.sh $(BUILD)/aster.img
else
	@echo "run: у QEMU нет GUI-бэкенда (GTK/SDL) - открываю Aster OS в браузере: http://localhost:4174/"
	python3 tools/qemu_web.py --port 4174 --vnc-display 7 --mem 128M --open
endif

# Отдельное окно QEMU с Aster OS (лог в build/gui.log, монитор в build/gui-monitor.sock)
run-gui: image
	./tools/qemu_gui.sh $(BUILD)/aster.img

# Живое окно Aster OS в браузере (QEMU VNC + HTTP/WebSocket-мост)
live: image
	python3 tools/qemu_web.py --port 4174 --vnc-display 7 --mem 128M --open

# Автопроверка: загрузка без окна, снимки экранов, ввод команд с клавиатуры,
# работа планировщика, ring 3, системных вызовов, драйверов и AsterFS;
# проверка debugcon-лога и сохранности файлов между перезапусками
test: image
	@printf 'theme=dark\ndemo=off\n' > $(BUILD)/oobe-test.txt
	python3 tools/mkfs.py $(BUILD)/test-fs.img --file /bin/hello=$(BUILD)/hello.exe --file /bin/sh=$(BUILD)/sh.exe --file /etc/oobe.done=$(BUILD)/oobe-test.txt
	python3 tools/mkimage.py $(BUILD)/stage1.bin $(BUILD)/stage2.bin $(BUILD)/kernel.bin $(BUILD)/init.bin $(BUILD)/test-fs.img $(BUILD)/test-base.img
	@cp $(BUILD)/test-base.img $(BUILD)/test.img
	python3 tools/qemu_probe.py $(BUILD)/test.img --debug $(BUILD)/debug.log \
		--shot-at 1.1:$(BUILD)/shot-stage2.png \
		--keys-at "2.0:h e l p ret" \
		--keys-at "2.4:m e m ret" \
		--keys-at "2.8:t e s t ret" \
		--keys-at "3.3:u p t i m e ret" \
		--keys-at "3.9:p s ret" \
		--monitor-at "4.2:mouse_move 80 40" \
		--monitor-at "4.35:mouse_button 1" \
		--monitor-at "4.45:mouse_button 0" \
		--keys-at "4.6:m o u s e ret" \
		--keys-at "5.2:u s e r ret" \
		--keys-at "5.7:l s ret" \
		--keys-at "6.1:c a t spc slash r e a d m e dot t x t ret" \
		--keys-at "7.3:l s spc slash b i n ret" \
		--keys-at "8.0:s t a t spc slash s e c r e t dot t x t ret" \
		--keys-at "9.3:c h m o d spc slash s e c r e t dot t x t spc 6 4 4 ret" \
		--keys-at "10.8:s t a t spc slash s e c r e t dot t x t ret" \
		--keys-at "12.1:m k d i r spc slash t m p ret" \
		--keys-at "13.0:w r i t e spc slash t m p slash n o t e dot t x t spc p r i v e t spc a s t e r f s ret" \
		--keys-at "15.4:c a t spc slash t m p slash n o t e dot t x t ret" \
		--keys-at "17.1:w r i t e spc slash p e r s i s t dot t x t spc p r i v e t spc a s t e r f s ret" \
		--keys-at "19.5:r m spc slash t m p slash n o t e dot t x t ret" \
		--keys-at "21.0:l s spc slash t m p ret" \
		--keys-at "21.7:d f ret" \
		--keys-at "22.1:r u n spc slash b i n slash h e l l o ret" \
		--shot-at 23.6:$(BUILD)/shot-kernel.png \
		--total 24.0 \
		--expect "S2: a20 active" \
		--expect "S2: e820 entries=" \
		--expect "S2: ata model=" \
		--expect "S2: framebuffer 1024x768x32 @ 0xfd000000 pitch=4096" \
		--expect "S2: kernel loaded at 0x100000 checksum ok" \
		--expect "S2: init module loaded at 0x300000 checksum ok" \
		--expect "S2: bootinfo at 0x6000 magic=ASTR" \
		--expect "S2: jumping to kernel" \
		--expect "K: bootinfo magic ok" \
		--expect "K: framebuffer 1024x768x32 @ 0xfd000000 pitch=4096" \
		--expect "K: gdt+tss loaded" \
		--expect "K: apic enabled base=0xfee00000" \
		--expect "K: ioapic keyboard=0x21 mouse=0x2c" \
		--expect "K: idt ready" \
		--expect "K: pit ok ticks=" \
		--expect "K: keyboard ready" \
		--expect "K: mouse ready" \
		--expect "K: memory: regions=7 usable_mb=127" \
		--expect "K: heap test ok" \
		--expect "K: asterfs mounted label=AsterFS blocks=1536 free_blocks=1428 inodes=128 free_inodes=114" \
		--expect "K: asterfs perms ok" \
		--expect "K: paging: own kernel page tables" \
		--expect "K: scheduler ready" \
		--expect "K: user init spawned id=3" \
		--expect "K: shell ready" \
		--expect "U: priwet iz kolca 3 (ring 3)" \
		--expect "U: CS=0x0000000000000023, CPL=3" \
		--expect "U: pid=3" \
		--expect "U: shag (posle yield) 3" \
		--expect "U: proveryayu izolyaciyu: chitayu 0x100000" \
		--expect "K: user fault handled task=init-3 vector=14" \
		--expect "cr2=0x0000000000100000 cpl=3 -> killed" \
		--expect "K: worker-1 done" \
		--expect "K: worker-2 done" \
		--expect "K: mouse click x=586 y=414 buttons=1" \
		--expect "K> help" --expect "K: help shown" \
		--expect "K> mem" --expect "K: mem shown" \
		--expect "K> test" --expect "K: heap test ok" \
		--expect "K> uptime" --expect "K: uptime shown" \
		--expect "K> ps" --expect "K: ps shown" \
		--expect "K> mouse" --expect "K: mouse shown" \
		--expect "K> user" --expect "K: user spawned id=4" \
		--expect "K: user fault handled task=init-4 vector=14" \
		--expect "K> ls" --expect "K: fs ls path=/ entries=5" \
		--expect "K: out   - -rw-r--r--    368   5 readme.txt" --expect "K: out   - -rw-------     72   8 secret.txt" \
		--expect "K> cat /readme.txt" \
		--expect "K: fs cat path=/readme.txt size=" \
		--expect "K: out AsterFS 1.0 - файловая система Aster OS." \
		--expect "K: fs ls path=/bin entries=2" --expect "K: out   - -rw-r--r--    711   9 hello" --expect "K: out   - -rw-r--r--  13256  10 sh" \
		--expect "K: fs stat path=/secret.txt ino=8" \
		--expect "mode=0600 uid=1000" \
		--expect "K: fs chmod path=/secret.txt mode=0644" \
		--expect "K: fs stat path=/secret.txt ino=8 size=72 mode=0644 uid=1000" \
		--expect "K: fs mkdir path=/tmp ino=14" \
		--expect "K: fs wrote path=/tmp/note.txt bytes=14" \
		--expect "K: fs cat path=/tmp/note.txt size=14" \
		--expect "K: out privet asterfs" \
		--expect "K: fs wrote path=/persist.txt bytes=14" \
		--expect "K: fs rm path=/tmp/note.txt" \
		--expect "K: fs ls path=/tmp entries=0" \
		--expect "K: fs df total=1536 free=" \
		--expect "K> run /bin/hello" \
		--expect "K: run path=/bin/hello id=5 size=671" \
		--expect "U: привет из AsterFS! программа /bin/hello загружена с диска" \
		--expect "U: программа завершается штатно, код 0" \
		--expect "K: task exited id=5 name=hello-5 code=0"
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug.log; then echo "error: FAIL/PANIC/EXCEPTION in debug.log"; exit 1; fi
	@echo "--- перезапуск: проверка сохранности файла на диске ---"
	python3 tools/qemu_probe.py $(BUILD)/test.img --debug $(BUILD)/debug2.log \
		--keys-at "2.8:c a t spc slash p e r s i s t dot t x t ret" \
		--total 4.3 \
		--expect "K: asterfs mounted label=AsterFS" \
		--expect "K: ui ready" \
		--expect "K> cat /persist.txt" \
		--expect "K: fs cat path=/persist.txt size=14" \
		--expect "K: out privet asterfs"
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug2.log; then echo "error: FAIL/PANIC/EXCEPTION in debug2.log"; exit 1; fi
	@echo "--- графическая оболочка Aster Shell: окна, приложения, тема ---"
	@cp $(BUILD)/test-base.img $(BUILD)/ui.img
	python3 tools/qemu_probe.py $(BUILD)/ui.img --debug $(BUILD)/debug3.log \
		--shot-at 2.60:$(BUILD)/shot-desktop.png \
		--monitor-at "3.00:mouse_move -30 362" \
		--monitor-at "3.12:mouse_button 1" \
		--monitor-at "3.22:mouse_button 0" \
		--keys-at "3.35:p r i v e t spc a s t e r" \
		--monitor-at "4.30:mouse_move 396 -578" \
		--monitor-at "4.42:mouse_button 1" \
		--monitor-at "4.52:mouse_button 0" \
		--shot-at 4.90:$(BUILD)/shot-ui-notes.png \
		--monitor-at "5.20:mouse_move -468 578" \
		--monitor-at "5.32:mouse_button 1" \
		--monitor-at "5.42:mouse_button 0" \
		--shot-at 5.80:$(BUILD)/shot-ui-files.png \
		--monitor-at "6.10:mouse_move -154 -524" \
		--monitor-at "6.22:mouse_button 1" \
		--monitor-at "6.32:mouse_button 0" \
		--monitor-at "6.70:mouse_move 0 0" \
		--monitor-at "6.82:mouse_button 1" \
		--monitor-at "6.92:mouse_button 0" \
		--monitor-at "7.30:mouse_move 0 80" \
		--monitor-at "7.42:mouse_button 1" \
		--monitor-at "7.52:mouse_button 0" \
		--shot-at 8.00:$(BUILD)/shot-ui-readme.png \
		--monitor-at "8.30:mouse_move 442 444" \
		--monitor-at "8.42:mouse_button 1" \
		--monitor-at "8.52:mouse_button 0" \
		--shot-at 8.90:$(BUILD)/shot-ui-launcher.png \
		--monitor-at "9.20:mouse_move -62 -371" \
		--monitor-at "9.32:mouse_button 1" \
		--monitor-at "9.42:mouse_button 0" \
		--monitor-at "9.90:mouse_move 13 -68" \
		--monitor-at "10.02:mouse_button 1" \
		--monitor-at "10.12:mouse_button 0" \
		--monitor-at "10.40:mouse_move 216 96" \
		--monitor-at "10.52:mouse_button 1" \
		--monitor-at "10.62:mouse_button 0" \
		--monitor-at "10.90:mouse_move -72 -48" \
		--monitor-at "11.02:mouse_button 1" \
		--monitor-at "11.12:mouse_button 0" \
		--monitor-at "11.40:mouse_move -144 144" \
		--monitor-at "11.52:mouse_button 1" \
		--monitor-at "11.62:mouse_button 0" \
		--shot-at 12.10:$(BUILD)/shot-ui-calc.png \
		--monitor-at "12.40:mouse_move -23 247" \
		--monitor-at "12.52:mouse_button 1" \
		--monitor-at "12.62:mouse_button 0" \
		--monitor-at "13.10:mouse_move -287 -333" \
		--monitor-at "13.22:mouse_button 1" \
		--monitor-at "13.32:mouse_button 0" \
		--monitor-at "13.70:mouse_move -25 65" \
		--monitor-at "13.82:mouse_button 1" \
		--monitor-at "13.92:mouse_button 0" \
		--shot-at 14.40:$(BUILD)/shot-ui-about.png \
		--monitor-at "14.70:mouse_move 24 268" \
		--monitor-at "14.82:mouse_button 1" \
		--monitor-at "14.92:mouse_button 0" \
		--monitor-at "15.30:mouse_move -182 -652" \
		--monitor-at "15.45:mouse_button 1" \
		--monitor-at "15.65:mouse_move 100 60" \
		--monitor-at "15.85:mouse_button 0" \
		--shot-at 16.50:$(BUILD)/shot-shell.png \
		--total 16.90 \
		--expect "K: ui ready" \
		--expect "K: ui open app=notes" \
		--expect "K: ui notes saved path=/notes.txt bytes=12" \
		--expect "K: ui files path=/ entries=6" \
		--expect "K: ui open app=files" \
		--expect "K: ui files path=/bin entries=3" \
		--expect "K: ui files path=/ entries=6" \
		--expect "K: ui files open file=/readme.txt bytes=368" \
		--expect "K: ui launcher open" \
		--expect "K: ui open app=calc" \
		--expect "K: ui calc expr=7*6 result=42" \
		--expect "K: ui open app=about" \
		--expect "K: ui theme=contrast" \
		--expect "K: ui accent=pink" \
		--expect "K: ui open app=terminal" \
		--expect "K: ui drag app=terminal x=160 y=130"
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug3.log; then echo "error: FAIL/PANIC/EXCEPTION in debug3.log"; exit 1; fi
	@echo "--- перезапуск ui.img: заметка, сохранённая из оболочки, на диске ---"
	python3 tools/qemu_probe.py $(BUILD)/ui.img --debug $(BUILD)/debug4.log \
		--keys-at "2.8:c a t spc slash n o t e s dot t x t ret" \
		--total 4.3 \
		--expect "K: asterfs mounted label=AsterFS" \
		--expect "K: ui ready" \
		--expect "K> cat /notes.txt" \
		--expect "K: fs cat path=/notes.txt size=12" \
		--expect "K: out privet aster"
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug4.log; then echo "error: FAIL/PANIC/EXCEPTION in debug4.log"; exit 1; fi
	@echo "--- пользовательская оболочка aster-sh (ring 3): файлы, spawn, TTY ---"
	@cp $(BUILD)/test-base.img $(BUILD)/sh.img
	python3 tools/qemu_probe.py $(BUILD)/sh.img --debug $(BUILD)/debug5.log \
		--keys-at "2.8:s h ret" \
		--keys-at "3.8:l s ret" \
		--keys-at "4.4:c a t spc slash e t c slash m o t d ret" \
		--keys-at "5.7:w r i t e spc slash s h n o t e dot t x t spc p r i v e t spc i z spc s h ret" \
		--keys-at "8.3:c a t spc slash s h n o t e dot t x t ret" \
		--keys-at "9.9:p i d ret" \
		--keys-at "10.3:r u n spc slash b i n slash h e l l o ret" \
		--shot-at 11.6:$(BUILD)/shot-user-shell.png \
		--keys-at "11.8:m k d i r spc slash s h d i r ret" \
		--keys-at "13.0:r m spc slash s h d i r ret" \
		--keys-at "14.0:e x i t ret" \
		--keys-at "14.9:e c h o spc b a c k ret" \
		--total 15.6 \
		--expect "K> sh" --expect "K: user shell spawned id=4" \
		--expect "K: tty aster-sh 0.2 · пользовательская оболочка (ring 3)" \
		--expect "K: tty pid=4 · введите help для списка команд" \
		--expect "K: tty sh> ls" \
		--expect "K: tty d drwxr-xr-x    512   2 bin" \
		--expect "K: tty - -rw-r--r--    368   5 readme.txt" \
		--expect "K: tty sh> cat /etc/motd" \
		--expect "K: tty Добро пожаловать в Aster OS!" \
		--expect "K: tty sh> write /shnote.txt privet iz sh" \
		--expect "K: tty записано 12 Б в /shnote.txt" \
		--expect "K: tty sh> cat /shnote.txt" \
		--expect "K: tty privet iz sh" \
		--expect "K: tty sh> pid" --expect "K: tty pid=4" \
		--expect "K: tty sh> run /bin/hello" \
		--expect "K: spawn path=/bin/hello id=5" \
		--expect "U: привет из AsterFS! программа /bin/hello загружена с диска" \
		--expect "K: task exited id=5 name=hello-5 code=0" \
		--expect "K: tty каталог создан: /shdir" \
		--expect "K: tty удалено: /shdir" \
		--expect "K: tty sh> exit" --expect "K: tty до свидания" \
		--expect "K: task exited id=4 name=sh-4 code=0" \
		--expect "K: ui shell detached" \
		--expect "K: out back"
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug5.log; then echo "error: FAIL/PANIC/EXCEPTION in debug5.log"; exit 1; fi
	@echo "--- юзабилити: разворот окна, кириллица RU/EN, cd/pwd, история, Tab ---"
	@cp $(BUILD)/test-base.img $(BUILD)/ux.img
	python3 tools/qemu_probe.py $(BUILD)/ux.img --debug $(BUILD)/debug6.log \
		--monitor-at "2.80:mouse_move 148 -289" \
		--monitor-at "2.95:mouse_button 1" \
		--monitor-at "3.05:mouse_button 0" \
		--monitor-at "3.50:mouse_move 304 -42" \
		--monitor-at "3.65:mouse_button 1" \
		--monitor-at "3.75:mouse_button 0" \
		--monitor-at "4.10:mouse_move -482 693" \
		--monitor-at "4.25:mouse_button 1" \
		--monitor-at "4.35:mouse_button 0" \
		--keys-at "4.70:p r i v e t spc" \
		--keys-at "5.20:ctrl_r" \
		--keys-at "5.40:n t c n" \
		--keys-at "5.75:ctrl_r" \
		--keys-at "5.95:ret" \
		--monitor-at "6.30:mouse_move 396 -578" \
		--monitor-at "6.45:mouse_button 1" \
		--monitor-at "6.55:mouse_button 0" \
		--shot-at 7.00:$(BUILD)/shot-ui-ru.png \
		--monitor-at "7.20:mouse_move -540 578" \
		--monitor-at "7.35:mouse_button 1" \
		--monitor-at "7.45:mouse_button 0" \
		--keys-at "7.80:s h ret" \
		--keys-at "8.70:e c h o spc" \
		--keys-at "9.10:ctrl_r" \
		--keys-at "9.30:g h b d t n" \
		--keys-at "9.75:ret" \
		--keys-at "10.10:ctrl_r" \
		--keys-at "10.40:c d spc d o c s ret" \
		--keys-at "11.00:p w d ret" \
		--keys-at "11.50:l s ret" \
		--keys-at "12.00:c a t spc a s t e r f s dot t x t ret" \
		--keys-at "13.30:c d spc dot dot ret" \
		--keys-at "13.90:p w d ret" \
		--keys-at "14.35:e c h o spc o n e ret" \
		--keys-at "15.20:e c h o spc t w o ret" \
		--keys-at "16.20:up" \
		--keys-at "16.50:ret" \
		--keys-at "16.95:h e tab" \
		--keys-at "17.45:ret" \
		--shot-at 17.80:$(BUILD)/shot-ui-ux.png \
		--keys-at "18.00:e x i t ret" \
		--total 19.0 \
		--expect "K: ui maximize app=terminal state=max" \
		--expect "K: ui maximize app=terminal state=restore" \
		--expect "K: ui open app=notes" \
		--expect "K: kbd layout=ru" --expect "K: kbd layout=en" \
		--expect "K: ui notes saved path=/notes.txt bytes=16" \
		--expect "K> sh" --expect "K: user shell spawned id=4" \
		--expect "K: tty sh> echo привет" --expect "K: tty привет" \
		--expect "K: tty sh/docs> pwd" --expect "K: tty /docs" \
		--expect "K: tty sh/docs> ls" --expect "K: tty - -rw-r--r--" \
		--expect "K: tty sh/docs> cat asterfs.txt" \
		--expect "K: tty sh> pwd" --expect "K: tty /" \
		--expect "K: tty sh> echo two" \
		--expect "K: tty sh> help " \
		--expect "K: tty команды aster-sh (ring 3):" \
		--expect "K: ui shell detached" \
		--expect "K: tty до свидания"
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug6.log; then echo "error: FAIL/PANIC/EXCEPTION in debug6.log"; exit 1; fi
	@echo "--- интерфейс: ресайз, двойной клик, сворачивание, курсор Заметок, клавиши Файлов ---"
	@cp $(BUILD)/test-base.img $(BUILD)/ux2.img
	python3 tools/qemu_probe.py $(BUILD)/ux2.img --debug $(BUILD)/debug7.log \
		--monitor-at "2.80:mouse_move 204 106" \
		--monitor-at "2.95:mouse_button 1" \
		--monitor-at "3.10:mouse_move 40 30" \
		--monitor-at "3.25:mouse_button 0" \
		--monitor-at "3.70:mouse_move -450 -425" \
		--monitor-at "3.85:mouse_button 1" \
		--monitor-at "3.93:mouse_button 0" \
		--monitor-at "4.05:mouse_button 1" \
		--monitor-at "4.13:mouse_button 0" \
		--monitor-at "4.60:mouse_move 0 -40" \
		--monitor-at "4.75:mouse_button 1" \
		--monitor-at "4.83:mouse_button 0" \
		--monitor-at "4.95:mouse_button 1" \
		--monitor-at "5.03:mouse_button 0" \
		--monitor-at "5.40:mouse_move 32 691" \
		--monitor-at "5.55:mouse_button 1" \
		--monitor-at "5.65:mouse_button 0" \
		--monitor-at "6.00:mouse_button 1" \
		--monitor-at "6.10:mouse_button 0" \
		--monitor-at "6.50:mouse_move 144 0" \
		--monitor-at "6.65:mouse_button 1" \
		--monitor-at "6.75:mouse_button 0" \
		--keys-at "7.10:a b d" \
		--keys-at "7.55:left" \
		--keys-at "7.85:c" \
		--keys-at "8.15:delete" \
		--keys-at "8.45:d" \
		--keys-at "8.75:home" \
		--keys-at "9.05:x" \
		--keys-at "9.35:end" \
		--keys-at "9.65:left" \
		--keys-at "9.95:y" \
		--monitor-at "10.35:mouse_move -10 -526" \
		--monitor-at "10.50:mouse_button 1" \
		--monitor-at "10.60:mouse_button 0" \
		--keys-at "10.90:z" \
		--monitor-at "11.30:mouse_move 406 -52" \
		--monitor-at "11.45:mouse_button 1" \
		--monitor-at "11.55:mouse_button 0" \
		--monitor-at "11.95:mouse_move -540 578" \
		--monitor-at "12.10:mouse_button 1" \
		--monitor-at "12.20:mouse_button 0" \
		--keys-at "12.60:c a t spc slash n o t e s dot t x t ret" \
		--monitor-at "14.00:mouse_move 72 0" \
		--monitor-at "14.15:mouse_button 1" \
		--monitor-at "14.25:mouse_button 0" \
		--keys-at "14.70:down" \
		--keys-at "15.00:ret" \
		--keys-at "15.80:left" \
		--keys-at "16.20:down" \
		--keys-at "16.50:down" \
		--keys-at "16.80:down" \
		--keys-at "17.10:down" \
		--keys-at "17.40:ret" \
		--shot-at 18.00:$(BUILD)/shot-ui-ux2.png \
		--total 18.30 \
		--expect "timer=250hz" \
		--expect "K: ui resize app=terminal w=692 h=442" \
		--expect "K: ui maximize app=terminal state=max" \
		--expect "K: ui maximize app=terminal state=restore" \
		--expect "K: ui minimize app=terminal" \
		--expect "K: ui open app=terminal" \
		--expect "K: ui open app=notes" \
		--expect "K: ui notes saved path=/notes.txt bytes=7" \
		--expect "K> cat /notes.txt" \
		--expect "K: out xabzcyd" \
		--expect "K: ui open app=files" \
		--expect "K: ui files path=/docs" \
		--expect "K: ui files path=/ entries=6" \
		--expect "K: ui files open file=/readme.txt bytes=368"
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug7.log; then echo "error: FAIL/PANIC/EXCEPTION in debug7.log"; exit 1; fi
	@echo "--- OOBE, Aster Dark и демо-сценарий ---"
	@cp $(BUILD)/aster.img $(BUILD)/oobe.img
	python3 tools/qemu_probe.py $(BUILD)/oobe.img --debug $(BUILD)/debug8.log \
		--shot-at 2.15:$(BUILD)/shot-oobe-1.png \
		--keys-at "2.35:ret" \
		--shot-at 2.55:$(BUILD)/shot-oobe-2.png \
		--keys-at "2.75:left" \
		--shot-at 2.95:$(BUILD)/shot-oobe-2-light.png \
		--keys-at "3.15:right" \
		--keys-at "3.45:ret" \
		--shot-at 3.70:$(BUILD)/shot-oobe-3.png \
		--keys-at "4.00:ret" \
		--shot-at 5.30:$(BUILD)/shot-demo.png \
		--monitor-at "5.60:mouse_move 186 362" \
		--monitor-at "5.75:mouse_button 1" \
		--monitor-at "5.82:mouse_button 0" \
		--monitor-at "6.10:mouse_move 56 -502" \
		--monitor-at "6.25:mouse_button 1" \
		--monitor-at "6.32:mouse_button 0" \
		--shot-at 7.00:$(BUILD)/shot-demo-button.png \
		--total 7.3 \
		--expect "K: ui oobe start" \
		--expect "K: ui oobe step=2" \
		--expect "K: ui oobe step=3" \
		--expect "K: ui theme=light" --expect "K: ui theme=dark" \
		--expect "K: ui oobe saved path=/etc/oobe.done" \
		--expect "K: ui oobe done theme=dark" \
		--expect "K: ui demo start" \
		--expect "K: user shell spawned id=4" \
		--expect "K: ui files path=/docs entries=4" \
		--expect "K: ui open app=files" \
		--expect "K: ui open app=terminal" \
		--expect "K: tty sh> ls /docs" \
		--expect "K: tty - -rw-r--r--    580  11 guide.txt" \
		--expect "K: tty - -rw-r--r--    364  12 aster-sh.txt" \
		--expect "K: ui launcher open" \
		--expect "K: ui launcher close"
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug8.log; then echo "error: FAIL/PANIC/EXCEPTION in debug8.log"; exit 1; fi
	@echo "--- перезапуск oobe.img: тема и демо без мастера ---"
	python3 tools/qemu_probe.py $(BUILD)/oobe.img --debug $(BUILD)/debug9.log \
		--shot-at 2.30:$(BUILD)/shot-demo-restart.png \
		--total 3.0 \
		--expect "K: asterfs mounted label=AsterFS" \
		--expect "K: ui demo start" \
		--expect "K: user shell spawned id=4" \
		--expect "K: ui files path=/docs entries=4" \
		--expect "K: tty sh> ls /docs"
	@if grep -q "K: ui oobe start" $(BUILD)/debug9.log; then echo "error: OOBE показан повторно"; exit 1; fi
	@if grep -qE "FAIL|PANIC|K: EXCEPTION" $(BUILD)/debug9.log; then echo "error: FAIL/PANIC/EXCEPTION in debug9.log"; exit 1; fi
	@echo "test: OK"

# Перегенерировать шрифт VGA (crates/aster-console/src/vga_font.rs) из TTF
font:
	python3 tools/genfont.py

clean:
	cargo clean
	rm -rf $(BUILD)
