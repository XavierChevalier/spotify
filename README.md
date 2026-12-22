# Sillon

Un lecteur de musique minimaliste pour Android, écrit en Rust, qui se connecte à votre compte Spotify Premium.

Sillon va à l'essentiel : écouter, chercher, retrouver sa bibliothèque. Pas de publicité, de podcasts, de vidéos ni de fil d'actualité. Le nom, le logo, le dessin et les icônes sont les siens ; l'application n'est ni éditée ni approuvée par Spotify.

![Accueil](crates/ui/tests/looks/home-french.png) ![Lecteur](crates/ui/tests/looks/player.png) ![Bibliothèque](crates/ui/tests/looks/library.png)

*Images des tests visuels : les artistes, les titres et les pochettes sont inventés.*

## Ce qu'il faut savoir avant

- **Un compte Premium est obligatoire.** Spotify l'exige pour toute application indépendante.
- **Il faut un identifiant client personnel**, gratuit. La marche à suivre est ci-dessous et dans l'application.
- **La musique peut jouer de deux façons :**
  - *Dans un autre lecteur* : Sillon pilote l'application officielle ou une enceinte, par l'interface officielle de Spotify.
  - *Dans Sillon* : au choix, grâce à [librespot](https://github.com/librespot-org/librespot). Cette bibliothèque n'est pas officielle et les conditions de Spotify ne l'autorisent pas : votre compte pourrait être restreint. Spotify refuse déjà cette lecture à certains comptes, surtout récents ; Sillon passe alors à l'autre lecteur et le dit.
- **Pas d'écoute hors connexion** : chaque titre demande une clé au service. La bibliothèque, elle, reste consultable.
- Les paroles, la radio et les titres populaires d'un artiste viennent de librespot : ils n'existent que si la lecture dans Sillon est activée.
- Balayer l'application hors des applications récentes arrête la musique jouée dans Sillon.

## Première connexion

1. Sur <https://developer.spotify.com/dashboard>, créez une application avec le nom de votre choix.
2. Comme adresse de redirection, saisissez `sillon://callback`, et cochez « Web API ».
3. Copiez l'identifiant client (*Client ID*) dans Sillon. Le secret est inutile : ne le donnez à personne.
4. Choisissez où jouer la musique. Ce choix se change dans les réglages.

## Construire

Il faut Rust (la version est fixée par `rust-toolchain.toml`), un JDK 21, et sous Linux `libasound2-dev` et `libfontconfig-dev`.

| Commande | Effet |
|---|---|
| `scripts/check.sh` | Format, clippy et tous les tests, visuels compris |
| `UPDATE_LOOKS=1 cargo test -p sillon-ui --test window` | Accepte le nouvel aspect des écrans |
| `scripts/bench.sh` | Mesure la vitesse et la compare aux budgets de `docs/budgets.tsv` |
| `scripts/build-apk.sh release arm64-v8a` | Construit l'APK (SDK 36, NDK et `cargo-ndk` nécessaires) |

Chaque *pull request* construit aussi un APK optimisé (ARM 64 bits), à télécharger dans les artefacts de la CI. Il est signé avec une clé de test, gardée d'une construction à l'autre : la nouvelle version s'installe par-dessus l'ancienne. Si Android la refuse, la clé a changé : désinstallez d'abord l'ancienne.

## Vitesse

Médianes mesurées par `scripts/bench.sh` sur un serveur à 2,1 GHz, sans carte graphique : elles servent à repérer un ralentissement, pas à prédire celles d'un téléphone. À 60 Hz, une image dure 16,6 ms.

| | Mesure | Budget |
|---|---|---|
| Une image de l'accueil | 4,8 ms | 16,6 ms |
| Une image pendant l'ouverture du lecteur | 7,1 ms | 16,6 ms |
| Une image en faisant défiler 10 000 titres | 12,0 ms | 16,6 ms |
| Chercher dans 10 000 titres, une lettre | 7,1 ms | 16,6 ms |
| Démarrer le cœur avec 10 000 titres aimés | 32 ms | 100 ms |
| Ouvrir la fenêtre et dessiner l'accueil | 8,8 ms | 50 ms |
| Décoder une seconde de musique | 1,6 ms | 10 ms |

## En savoir plus

- [Architecture](docs/ARCHITECTURE.md), [décisions](docs/adr), [design](docs/DESIGN.md), [contribuer](docs/CONTRIBUTING.md) (en anglais, comme le code)

Licence : GPL-3.0, comme l'édition libre de Slint.
