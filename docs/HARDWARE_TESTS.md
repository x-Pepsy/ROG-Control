# Verifiche su hardware reale

I test automatici usano un filesystem e un driver NVIDIA finti: controllano la logica,
non il comportamento del firmware. Queste verifiche vanno fatte sulla macchina vera.

Prima di iniziare:

```bash
sudo systemctl stop rog-control-daemon
sudo rog-control-daemon --probe > probe.json   # legge soltanto
sudo systemctl start rog-control-daemon
journalctl -fu rog-control-daemon              # in un secondo terminale
```

`probe.json` contiene il nome del computer: toglilo prima di allegarlo a una segnalazione.

## ROG Strix G713RM

| # | Prova | Atteso |
|---|---|---|
| 1 | Aggiornare da una versione precedente | modalità, curve e limite di ricarica conservati; nessun PPT a 5 W |
| 2 | Curva su CPU e GPU, poi "Auto BIOS" solo sulla GPU | `pwm1_enable` = 1, `pwm2_enable` = 2 |
| 3 | Curva attiva, poi cambio modalità | la curva resta attiva |
| 4 | PPT personalizzato, poi "Ripristina auto" | sotto carico la potenza torna quella del profilo |
| 5 | Modalità manuale, staccare e riattaccare l'alimentatore | profilo batteria, poi profilo AC |
| 6 | Sospendere e risvegliare | curve, PPT, offset e Aura tornano entro pochi secondi |
| 7 | Fn+F5 | la modalità mostrata segue il profilo scelto |
| 8 | Modalità ibrida senza applicazioni sulla dGPU, GUI aperta 2 minuti | `power/runtime_status` della dGPU diventa `suspended` e ci resta |
| 9 | Come sopra, con un offset salvato | annotare se la dGPU riesce ancora a sospendersi |
| 10 | Standard → Eco → riavvio → Ultimate → riavvio → Standard | nessun errore; `gpu_mux_mode` e `dgpu_disable` corretti |
| 11 | Luminosità all'1% in modalità ibrida e Ultimate | schermo leggibile, si muove il pannello giusto |
| 12 | Effetto Aura, poi riavvio | effetto ripristinato |

File utili:

```bash
grep . /sys/class/hwmon/hwmon*/name
grep . /sys/devices/platform/asus-nb-wmi/{ppt_*,nv_*} 2>/dev/null
cat /sys/firmware/acpi/platform_profile
grep . /sys/bus/pci/devices/*/power/runtime_status
```

## TUF GAMING X670E-PLUS WIFI (e altre schede madri desktop ASUS)

Tieni sotto controllo le temperature e annota le curve del BIOS prima di iniziare.

| # | Prova | Atteso |
|---|---|---|
| 1 | `--probe` | compaiono le ventole collegate, con 4 punti ciascuna, e il controller Aura |
| 2 | Individuare i connettori | rallentare una ventola alla volta e scrivere i nomi in `fan_labels` |
| 3 | Curva su una ventola | i giri cambiano; le altre ventole restano invariate |
| 4 | "Auto BIOS" sulla stessa ventola | tornano i quattro punti originali |
| 5 | Riavviare con una curva salvata, poi "Auto BIOS" | tornano i valori del BIOS |
| 6 | Sospendere e risvegliare | la curva viene riapplicata |
| 7 | Modalità Silenziosa, Prestazioni, Turbo | cambia `energy_performance_preference` |
| 8 | Offset e limite di potenza della GPU | visibili con `nvidia-smi -q -d CLOCK,POWER` |
| 9 | Aura: statico rosso, ciclo colore, poi spegnere e riaccendere | LED della scheda e connettori cambiano; l'effetto resta |

Se le ventole non compaiono: `sudo modprobe nct6775; sudo dmesg | grep -i nct`. Un messaggio
su un conflitto di risorse ACPI indica che il kernel non riconosce ancora la scheda.
