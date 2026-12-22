#!/usr/bin/env bash
# Installa ROG Control: binari, demone systemd, voce di menu e icona.
set -euo pipefail

cd "$(dirname "$0")"

GROUP="rog-control"
SUDO=""
TARGET_USER="${SUDO_USER:-}"
if [[ $EUID -ne 0 ]]; then
    SUDO="sudo"
    TARGET_USER="$(id -un)"
fi

echo "==> Compilazione release"
cargo build --release --locked
# L'interfaccia nuova (gui/) non è ancora completa: si installa la precedente.
cargo build --release --locked --manifest-path legacy/Cargo.toml

echo "==> Installazione binari in /usr/local/bin"
$SUDO install -Dm755 legacy/target/release/rog-control /usr/local/bin/rog-control
$SUDO install -Dm755 target/release/rog-control-daemon /usr/local/bin/rog-control-daemon

echo "==> Gruppo $GROUP"
$SUDO install -Dm644 packaging/rog-control.sysusers /usr/local/lib/sysusers.d/rog-control.conf
if ! getent group "$GROUP" >/dev/null; then
    $SUDO groupadd --system "$GROUP"
fi
NEEDS_LOGIN=0
if [[ -n "$TARGET_USER" && "$TARGET_USER" != "root" ]] \
    && ! id -nG "$TARGET_USER" | tr ' ' '\n' | grep -qx "$GROUP"; then
    $SUDO usermod -aG "$GROUP" "$TARGET_USER"
    NEEDS_LOGIN=1
fi

echo "==> Installazione unit systemd"
$SUDO install -Dm644 packaging/rog-control-daemon.service /etc/systemd/system/rog-control-daemon.service

# Sulle schede madri desktop ASUS ventole e temperature passano dal chip Nuvoton,
# il cui driver non viene caricato da solo.
vendor="$(cat /sys/class/dmi/id/board_vendor 2>/dev/null || true)"
if [[ "$vendor" == ASUS* ]] && ! compgen -G "/sys/class/power_supply/BAT*" >/dev/null; then
    echo "==> Driver sensori della scheda madre (nct6775)"
    if $SUDO modprobe nct6775 2>/dev/null; then
        echo nct6775 | $SUDO tee /etc/modules-load.d/rog-control.conf >/dev/null
    else
        echo "    chip non riconosciuto dal kernel: controllo ventole non disponibile"
    fi
fi

echo "==> Installazione voce di menu e icona"
$SUDO install -Dm644 packaging/rog-control.desktop /usr/share/applications/rog-control.desktop
for size in 16 24 32 48 64 128 256 512; do
    $SUDO install -Dm644 "packaging/icons/rog-control-${size}.png" \
        "/usr/share/icons/hicolor/${size}x${size}/apps/rog-control.png"
done
$SUDO gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true

echo "==> Documentazione"
$SUDO install -Dm644 README.md /usr/local/share/doc/rog-control/README.md
$SUDO install -Dm644 packaging/device.json.example /usr/local/share/doc/rog-control/device.json.example

echo "==> Attivazione demone"
$SUDO systemctl daemon-reload
$SUDO systemctl enable rog-control-daemon.service
# restart e non "enable --now": negli aggiornamenti va avviato il binario nuovo.
$SUDO systemctl restart rog-control-daemon.service
$SUDO systemctl --no-pager --lines=0 status rog-control-daemon.service || true

echo
if [[ $NEEDS_LOGIN -eq 1 ]]; then
    echo "L'utente $TARGET_USER è stato aggiunto al gruppo $GROUP:"
    echo "esci e rientra nella sessione (o riavvia) prima di aprire ROG Control."
fi
echo "Fatto. Avvia 'ROG Control' dal menu applicazioni oppure esegui: rog-control"
