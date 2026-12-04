# Hearsmith — Français
# Phrases courtes et humaines : le lecteur n'est pas technicien. On tutoie.

## Langue

language-name = Français
language-title = Langue
language-instruction = Choisis la langue de Hearsmith.
language-follow-system = Comme Windows

## Formats

number-decimal-separator = ,
number-group-separator = { " " }
format-date = { $day }/{ $month }/{ $year }
list-separator = {", "}
list-and = { $first } et { $last }
unit-khz = { $value }{ " " }kHz
unit-kbps = { $value }{ " " }kbit/s
unit-ms = { $value }{ " " }ms

## Icône et menu

app-name = Hearsmith
tray-tooltip-ok = Hearsmith : tout sonne bien
tray-tooltip-pending = { $count ->
    [one] Hearsmith : 1 point peut être amélioré
   *[other] Hearsmith : { $count } points peuvent être améliorés
}
menu-open = Ouvrir Hearsmith
menu-check-updates = Rechercher une mise à jour
menu-auto-updates = Rechercher les mises à jour automatiquement
menu-start-with-windows = Lancer au démarrage de Windows
menu-language = Langue…
menu-quit = Quitter

## Vue d'ensemble

overview-all-good = Tout sonne bien.
overview-pending = { $count ->
    [one] 1 point peut être amélioré.
   *[other] { $count } points peuvent être améliorés.
}
overview-no-devices = Aucune enceinte, aucun casque ni aucune TV pour l'instant. Hearsmith te préviendra dès qu'un appareil apparaît.
overview-instruction = Choisis un appareil pour voir ce qui se passe.
overview-status-ok = Tout va bien
overview-status-improvement = Peut être amélioré
overview-status-problem = À corriger
button-close = Fermer

## Écran d'un appareil

device-manage = Laisser Hearsmith surveiller cet appareil
button-fix = Corriger
button-not-now = Pas maintenant
button-no-thanks = Non merci
button-no-thanks-note = Hearsmith ne le proposera plus pour cet appareil.
button-undo = Revenir comme avant
button-undo-note = Annule tout ce que Hearsmith a changé pour cet appareil.
details-show = Détails
details-hide = Masquer les détails

## Constats : une phrase chacun

finding-hdmi-all-good = { $device } est bien réglé.
finding-hdmi-stereo-only = { $device } joue le son en stéréo. Rien à améliorer ici.
finding-hdmi-unknown-sink = Hearsmith n'arrive pas à savoir ce que { $device } sait faire. Allume-le et Hearsmith vérifiera à nouveau.
finding-atmos-available = { $device } gère le Dolby Atmos. Installer l'appli gratuite Dolby Access pour l'activer ?
finding-atmos-ready = { $device } est prêt pour le Dolby Atmos.
finding-dtsx-available = { $device } gère le DTS:X. Installer l'appli gratuite DTS Sound Unbound pour l'activer ?
finding-dtsx-ready = { $device } est prêt pour le DTS:X.
finding-format-refused = { $device } gère le { $format }, mais Windows n'arrive pas à l'envoyer. Vérifie le câble et, dans les réglages de la TV ou de l'ampli, mets la sortie audio sur « Auto », « Bitstream » ou « Passthrough ».
finding-handsfree-active = { $device } est passé en qualité téléphone parce que { $apps } utilise son micro.
finding-handsfree-blocked = { $device } reste toujours en haute qualité. Son micro ne fonctionne pas en Bluetooth.
finding-bt-all-good = { $device } joue en haute qualité.

## Propositions : le bouton et une ligne d'explication

proposal-install-dolby-access = Installer Dolby Access
proposal-install-dolby-access-note = Appli gratuite du Microsoft Store, éditée par Dolby.
proposal-install-dts-sound-unbound = Installer DTS Sound Unbound
proposal-install-dts-sound-unbound-note = Appli gratuite du Microsoft Store, éditée par DTS.
proposal-block-hands-free = Garder la musique en haute qualité
proposal-block-hands-free-note = Le micro du casque ne marchera plus en Bluetooth. Tu peux annuler quand tu veux.

confirm-handsfree-title = Garder { $device } en haute qualité ?
confirm-handsfree-body = Son micro ne marchera plus en Bluetooth (appels, Discord, Teams…). Windows va te demander l'autorisation.
confirm-continue = Continuer
button-cancel = Annuler

## Progression et résultats

progress-installing = Installation de { $app }…
progress-applying = Correction en cours…
progress-undoing = Retour à l'état d'avant…
result-done = C'est fait !
result-undone = Tout est revenu comme avant.
result-failed = Ça n'a pas marché. Rien n'a été modifié.
error-elevation-declined = Hearsmith a besoin de ton autorisation pour changer ce réglage. Rien n'a été modifié.
error-winget-missing = L'installateur du Microsoft Store n'est pas disponible sur ce PC. Installe « Programme d'installation d'application » depuis le Microsoft Store, puis réessaie.

## Étapes guidées (ce que Hearsmith ne peut pas faire seul)

guide-title = Une dernière étape
guide-dolby-access = Dolby Access va s'ouvrir. Choisis « Home theater », puis suis ses étapes.
guide-dts-sound-unbound = DTS Sound Unbound va s'ouvrir. Choisis « DTS:X for home theater », puis suis ses étapes.
guide-spatial = Ensuite, dans les paramètres de son, ouvre { $device } et, sous « Son spatial », choisis { $format }.
guide-open-app = Ouvrir { $app }
guide-open-sound-settings = Ouvrir les paramètres de son

## Notifications

notify-click = Clique pour voir comment corriger.

## Détails (techniques, repliés par défaut)

details-announced = Annoncé par l'appareil : { $formats }
details-accepted = Accepté par Windows : { $formats }
details-not-probed = Impossible d'interroger Windows (sortie occupée ou en veille).
details-no-edid = Aucun EDID trouvé pour cette sortie.
details-pcm-channels = PCM multicanal : jusqu'à { $channels } canaux
details-none = aucun
details-bt-address = Adresse Bluetooth : { $address }
details-bt-handsfree-on = Profil mains libres (HFP) : activé
details-bt-handsfree-off = Profil mains libres (HFP) : désactivé
details-bt-handsfree-unknown = Profil mains libres (HFP) : inconnu
details-bt-codec = Codec : { $codec }
details-bt-codec-unknown = Codec : pas encore visible (nécessite le pilote optionnel)
details-bt-mic-users = Micro utilisé par : { $apps }

## Pilote expérimental (M3) : un casque à la fois, toujours annulable
# Variables : $device

a2dp-use = Utiliser Hearsmith pour ce casque (expérimental)
a2dp-use-note = De meilleurs codecs (LDAC, aptX HD, aptX). Version de test : nécessite le mode test de Windows.
a2dp-stop = Ne plus utiliser Hearsmith pour ce casque
a2dp-stop-note = Revenir au pilote Bluetooth de Windows.
a2dp-confirm-title = Essayer le pilote Bluetooth de Hearsmith sur { $device } ?
a2dp-confirm-body = C'est une première version de test. Hearsmith remplace le pilote de Windows pour la partie musique de ce casque uniquement, afin d'utiliser de meilleurs codecs. Tes autres appareils ne sont pas touchés. « Revenir comme avant » rétablit le pilote de Windows à tout moment. Windows va te demander ton autorisation.
a2dp-testmode-title = Il faut d'abord activer le mode test de Windows
a2dp-testmode-body = Le mode test permet à Windows de charger des pilotes que Microsoft n'a pas signés, comme cette version de test. Windows affiche alors « Mode test » dans un coin de l'écran. Il faudra redémarrer ton PC.
a2dp-testmode-restart-title = Redémarre ton PC
a2dp-testmode-restart = Ensuite, rouvre Hearsmith et clique à nouveau sur « Utiliser Hearsmith pour ce casque ».
a2dp-secure-boot-title = Le démarrage sécurisé est activé
a2dp-secure-boot = Windows refuse le mode test tant que le démarrage sécurisé (Secure Boot) est activé : le pilote expérimental ne peut pas fonctionner sur ce PC. Rien n'a été modifié.
a2dp-enabled = C'est fait ! { $device } utilise maintenant Hearsmith.
a2dp-enabled-note = Lance de la musique : le codec apparaît dans « Détails ». Si tu n'entends rien, choisis à nouveau le casque dans la liste des sorties audio de Windows.
a2dp-disabled = { $device } utilise à nouveau le pilote Bluetooth de Windows.
error-a2dp-package = Cette copie de Hearsmith ne contient pas le pilote expérimental. Utilise une version officielle.
error-a2dp-failed = Ça n'a pas marché. Vérifie que le casque est allumé et connecté, puis réessaie.

## Mises à jour

update-title = Mise à jour de Hearsmith
update-available = Hearsmith { $version } est disponible.
update-available-note = Hearsmith va se fermer, se mettre à jour et redémarrer. Ça prend quelques secondes.
update-install = Installer la mise à jour
update-later = Plus tard
update-skip = Ignorer cette version
update-notes = Nouveautés
update-up-to-date = Hearsmith est à jour (version { $version }).
update-check-failed = Impossible de vérifier les mises à jour. Vérifie ta connexion internet et réessaie.
update-downloading = Téléchargement de la mise à jour…
update-failed = La mise à jour n'a pas pu être installée. Ta version actuelle fonctionne toujours.
update-notification = Hearsmith { $version } est disponible. Clique pour l'installer.
