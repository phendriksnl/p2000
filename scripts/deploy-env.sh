# Gedeeld door de deployscripts (sourcen, niet uitvoeren).
# Deploydoelen en paden staan niet in de repo: ze komen uit de omgeving of uit het lokale, niet-getrackte
# bestand ${XDG_CONFIG_HOME:-~/.config}/p2000/deploy.env (voorbeeld: deploy/deploy.env.example).
# Waarden die al in de omgeving staan gaan voor.

DEPLOY_VARS="P2000_COREMP135_HOST P2000_WEB_HOST P2000_SDR_HOSTS P2000_DB_PASS_FILE P2000_DB_LEZER_PASS_FILE P2000_VRIENDEN_IF"
DEPLOY_ENV="${P2000_DEPLOY_ENV:-${XDG_CONFIG_HOME:-$HOME/.config}/p2000/deploy.env}"
if [ -f "$DEPLOY_ENV" ]; then
  declare -A _omgeving=()
  for _v in $DEPLOY_VARS; do [ -n "${!_v:-}" ] && _omgeving[$_v]="${!_v}"; done
  # shellcheck disable=SC1090
  . "$DEPLOY_ENV"
  for _v in "${!_omgeving[@]}"; do printf -v "$_v" '%s' "${_omgeving[$_v]}"; done
  unset _omgeving _v
fi

# verplicht NAAM: stopt met een duidelijke melding als de variabele leeg is.
verplicht() {
  if [ -z "${!1:-}" ]; then
    echo "fout: $1 is niet ingesteld. Zet hem in de omgeving of in $DEPLOY_ENV (zie deploy/deploy.env.example)." >&2
    exit 1
  fi
}
