#!/bin/sh
# Menu for ic9700-diag. Keep this file next to ic9700-diag and run it from a terminal.
cd "$(dirname "$0")" || exit 1
chmod +x ./ic9700-diag 2>/dev/null
[ -f settings.sh ] && . ./settings.sh
# Test-build defaults: press Enter to keep them.
[ -z "$RADIO_IP" ] && printf 'Radio IP address [192.168.50.57]: ' && read -r RADIO_IP
[ -z "$RADIO_IP" ] && RADIO_IP=192.168.50.57
[ -z "$ICOM_USER" ] && printf 'Radio network user name [KQ4WLR]: ' && read -r ICOM_USER
[ -z "$ICOM_USER" ] && ICOM_USER=KQ4WLR
printf 'RADIO_IP=%s\nICOM_USER=%s\n' "$RADIO_IP" "$ICOM_USER" > settings.sh
printf 'Radio network password (not saved): '
stty -echo 2>/dev/null; read -r ICOM_PASSWORD; stty echo 2>/dev/null; echo
export ICOM_PASSWORD
REFL=REF030
MODULE=C
while true; do
  echo
  echo "===== IC-9700 diagnostic  (radio $RADIO_IP, user $ICOM_USER) ====="
  echo "  1  Radio link: log in over the network and read the radio (30 seconds)"
  echo "  2  Terminal Mode: key up a few times while this runs (2 minutes)"
  echo "  3  Reflector: listen to $REFL $MODULE (5 minutes)"
  echo "  4  Everything together, reflector audio plays on the radio (5 minutes)"
  echo "  5  Reflector scan: ask a dozen reflectors to answer (10 seconds)"
  echo "  6  Choose a different reflector or module"
  echo "  7  Quit"
  printf 'Pick a number: '; read -r choice
  case "$choice" in
    1) ./ic9700-diag radio --radio-ip "$RADIO_IP" --user "$ICOM_USER" --set-dv ;;
    2) ./ic9700-diag terminal --only-radio "$RADIO_IP" --seconds 120 ;;
    3) ./ic9700-diag reflector --reflector "$REFL" --module "$MODULE" --seconds 300 ;;
    4) ./ic9700-diag all --radio-ip "$RADIO_IP" --user "$ICOM_USER" --set-dv --reflector "$REFL" --module "$MODULE" --seconds 300 ;;
    5) ./ic9700-diag scan ;;
    6) printf 'Reflector [%s]: ' "$REFL"; read -r r; [ -n "$r" ] && REFL=$r
       printf 'Module letter [%s]: ' "$MODULE"; read -r m; [ -n "$m" ] && MODULE=$m ;;
    7) exit 0 ;;
  esac
done
