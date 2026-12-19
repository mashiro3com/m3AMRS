//! 9 言語の文字列表。本体 (m3-core の i18n) と同じ言語: ja, en, zh, tw, ko, de, fr, it, es
//! キーは日本語の原文。`{}` は、前から順に値が入る。

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Ja,
    En,
    Zh,
    Tw,
    Ko,
    De,
    Fr,
    It,
    Es,
}

pub const LANGS: [Lang; 9] = [Lang::Ja, Lang::En, Lang::Zh, Lang::Tw, Lang::Ko, Lang::De, Lang::Fr, Lang::It, Lang::Es];

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Ja => "ja",
            Lang::En => "en",
            Lang::Zh => "zh",
            Lang::Tw => "zh-tw",
            Lang::Ko => "ko",
            Lang::De => "de",
            Lang::Fr => "fr",
            Lang::It => "it",
            Lang::Es => "es",
        }
    }
    pub fn from_code(s: &str) -> Option<Lang> {
        LANGS.iter().copied().find(|l| l.code() == s)
    }
    /// その言語の、自分自身での名前
    pub fn name(self) -> &'static str {
        match self {
            Lang::Ja => "日本語",
            Lang::En => "English",
            Lang::Zh => "简体中文",
            Lang::Tw => "繁體中文",
            Lang::Ko => "한국어",
            Lang::De => "Deutsch",
            Lang::Fr => "Français",
            Lang::It => "Italiano",
            Lang::Es => "Español",
        }
    }
    fn col(self) -> usize {
        LANGS.iter().position(|l| *l == self).unwrap_or(1)
    }
}

/// 日本語の原文 → 言語ごとの文字列 (日本語・英語は、呼び出し側が渡したものをそのまま使う)
pub fn tr(l: Lang, ja: &'static str, en: &'static str) -> &'static str {
    match l {
        Lang::Ja => ja,
        Lang::En => en,
        _ => TABLE.iter().find(|r| r[0] == ja).map(|r| r[l.col()]).unwrap_or(en),
    }
}

/// `{}` を、前から順に値に置き換える
pub fn fill(template: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut rest = template;
    let mut i = 0;
    while let Some(p) = rest.find("{}") {
        out.push_str(&rest[..p]);
        out.push_str(args.get(i).map(|s| s.as_str()).unwrap_or(""));
        i += 1;
        rest = &rest[p + 2..];
    }
    out.push_str(rest);
    out
}

type Row = [&'static str; 9];

static TABLE: &[Row] = &[
    ["管理者として起動できませんでした: {}", "Could not start with administrator rights: {}", "无法以管理员身份启动：{}", "無法以系統管理員身分啟動：{}", "관리자 권한으로 시작할 수 없습니다: {}", "Start mit Administratorrechten nicht möglich: {}", "Impossible de démarrer en administrateur : {}", "Impossibile avviare come amministratore: {}", "No se pudo iniciar como administrador: {}"],
    ["完了", "Done", "完成", "完成", "완료", "Fertig", "Terminé", "Fatto", "Listo"],
    ["管理者権限の許可が、キャンセルされました。「このPCの全員」を使うには、許可が必要です。", "The administrator permission was cancelled. It is required to install for all users.", "已取消管理员权限的授权。为所有用户安装需要此授权。", "已取消系統管理員權限的授權。為所有使用者安裝需要此授權。", "관리자 권한 허용이 취소되었습니다. 모든 사용자용으로 설치하려면 허용이 필요합니다.", "Die Administratorberechtigung wurde abgebrochen. Sie ist für die Installation für alle Benutzer erforderlich.", "L'autorisation administrateur a été annulée. Elle est requise pour installer pour tous les utilisateurs.", "L'autorizzazione di amministratore è stata annullata. È necessaria per installare per tutti gli utenti.", "Se canceló el permiso de administrador. Es necesario para instalar para todos los usuarios."],
    ["管理者権限での作業に失敗しました (コード {})。", "The administrator task failed (code {}).", "管理员权限下的操作失败 (代码 {})。", "系統管理員權限下的操作失敗 (代碼 {})。", "관리자 권한 작업에 실패했습니다 (코드 {}).", "Die Administrator-Aufgabe ist fehlgeschlagen (Code {}).", "La tâche administrateur a échoué (code {}).", "Operazione di amministratore non riuscita (codice {}).", "Falló la tarea de administrador (código {})."],
    ["準備しています", "Getting ready", "正在准备", "正在準備", "준비하는 중", "Vorbereitung", "Préparation", "Preparazione", "Preparando"],
    ["フォルダを作れませんでした: {}", "Could not create the folder: {}", "无法创建文件夹：{}", "無法建立資料夾：{}", "폴더를 만들 수 없습니다: {}", "Ordner konnte nicht erstellt werden: {}", "Impossible de créer le dossier : {}", "Impossibile creare la cartella: {}", "No se pudo crear la carpeta: {}"],
    ["インストーラーが壊れています: {}", "The installer is damaged: {}", "安装程序已损坏：{}", "安裝程式已損毀：{}", "설치 프로그램이 손상되었습니다: {}", "Das Installationsprogramm ist beschädigt: {}", "Le programme d'installation est endommagé : {}", "Il programma di installazione è danneggiato: {}", "El instalador está dañado: {}"],
    ["{} を書き出しています", "Writing {}", "正在写入 {}", "正在寫入 {}", "{} 쓰는 중", "{} wird geschrieben", "Écriture de {}", "Scrittura di {}", "Escribiendo {}"],
    ["{} を書けませんでした: {}", "Could not write {}: {}", "无法写入 {}：{}", "無法寫入 {}：{}", "{}을(를) 쓸 수 없습니다: {}", "{} konnte nicht geschrieben werden: {}", "Impossible d'écrire {} : {}", "Impossibile scrivere {}: {}", "No se pudo escribir {}: {}"],
    ["{} を置き換えられませんでした。m3imdl を終了してから、もう一度お試しください。", "Could not replace {}. Quit m3imdl and try again.", "无法替换 {}。请先退出 m3imdl，然后重试。", "無法取代 {}。請先結束 m3imdl，然後重試。", "{}을(를) 교체할 수 없습니다. m3imdl를 종료한 후 다시 시도하세요.", "{} konnte nicht ersetzt werden. Beenden Sie m3imdl und versuchen Sie es erneut.", "Impossible de remplacer {}. Quittez m3imdl puis réessayez.", "Impossibile sostituire {}. Chiudi m3imdl e riprova.", "No se pudo reemplazar {}. Cierra m3imdl e inténtalo de nuevo."],
    ["仕上げをしています", "Finishing up", "正在收尾", "正在收尾", "마무리하는 중", "Abschluss", "Finalisation", "Completamento", "Finalizando"],
    ["m3imdl をアンインストール", "Uninstall m3imdl", "卸载 m3imdl", "解除安裝 m3imdl", "m3imdl 제거", "m3imdl deinstallieren", "Désinstaller m3imdl", "Disinstalla m3imdl", "Desinstalar m3imdl"],
    ["登録しています", "Registering", "正在注册", "正在登錄", "등록하는 중", "Registrierung", "Enregistrement", "Registrazione", "Registrando"],
    ["「アプリと機能」への登録に失敗しました。このPCの全員向けには、管理者権限が必要です。", "Could not register in Apps & features. Installing for all users needs administrator rights.", "无法注册到“应用和功能”。为所有用户安装需要管理员权限。", "無法登錄到「應用程式與功能」。為所有使用者安裝需要系統管理員權限。", "'앱 및 기능'에 등록하지 못했습니다. 모든 사용자용 설치에는 관리자 권한이 필요합니다.", "Registrierung unter „Apps & Features“ fehlgeschlagen. Die Installation für alle Benutzer erfordert Administratorrechte.", "Échec de l'enregistrement dans Applications et fonctionnalités. L'installation pour tous les utilisateurs nécessite les droits administrateur.", "Registrazione in App e funzionalità non riuscita. L'installazione per tutti gli utenti richiede i diritti di amministratore.", "No se pudo registrar en Aplicaciones y características. Instalar para todos los usuarios requiere derechos de administrador."],
    ["ファイルを削除しています", "Removing files", "正在删除文件", "正在刪除檔案", "파일을 삭제하는 중", "Dateien werden entfernt", "Suppression des fichiers", "Rimozione dei file", "Eliminando archivos"],
    ["{} を削除できません。m3imdl を終了してから、もう一度お試しください。({})", "Could not remove {}. Quit m3imdl and try again. ({})", "无法删除 {}。请先退出 m3imdl，然后重试。({})", "無法刪除 {}。請先結束 m3imdl，然後重試。({})", "{}을(를) 삭제할 수 없습니다. m3imdl를 종료한 후 다시 시도하세요. ({})", "{} konnte nicht entfernt werden. Beenden Sie m3imdl und versuchen Sie es erneut. ({})", "Impossible de supprimer {}. Quittez m3imdl puis réessayez. ({})", "Impossibile rimuovere {}. Chiudi m3imdl e riprova. ({})", "No se pudo eliminar {}. Cierra m3imdl e inténtalo de nuevo. ({})"],
    ["{} を削除しました", "Removed {}", "已删除 {}", "已刪除 {}", "{} 삭제됨", "{} entfernt", "{} supprimé", "{} rimosso", "{} eliminado"],
    ["ショートカットを削除しています", "Removing shortcuts", "正在删除快捷方式", "正在刪除捷徑", "바로 가기를 삭제하는 중", "Verknüpfungen werden entfernt", "Suppression des raccourcis", "Rimozione dei collegamenti", "Eliminando accesos directos"],
    ["登録を削除しています", "Removing registration", "正在删除注册信息", "正在移除登錄資訊", "등록 정보를 삭제하는 중", "Registrierung wird entfernt", "Suppression de l'enregistrement", "Rimozione della registrazione", "Eliminando el registro"],
    ["ユーザーのデータを確認しています", "Checking your data", "正在检查用户数据", "正在檢查使用者資料", "사용자 데이터를 확인하는 중", "Benutzerdaten werden geprüft", "Vérification de vos données", "Controllo dei dati utente", "Comprobando tus datos"],
    ["アップデート", "Update", "更新", "更新", "업데이트", "Aktualisieren", "Mettre à jour", "Aggiorna", "Actualizar"],
    ["インストーラー", "Installer", "安装程序", "安裝程式", "설치 프로그램", "Installationsprogramm", "Programme d'installation", "Programma di installazione", "Instalador"],
    ["アンインストーラー", "Uninstaller", "卸载程序", "解除安裝程式", "제거 프로그램", "Deinstallationsprogramm", "Programme de désinstallation", "Programma di disinstallazione", "Desinstalador"],
    ["インストール先", "Install location", "安装位置", "安裝位置", "설치 위치", "Installationsort", "Emplacement d'installation", "Percorso di installazione", "Ubicación de instalación"],
    ["インストール先のフォルダを選んでください", "Choose an install folder", "选择安装文件夹", "選擇安裝資料夾", "설치 폴더를 선택하세요", "Installationsordner auswählen", "Choisissez un dossier d'installation", "Scegli la cartella di installazione", "Elige una carpeta de instalación"],
    ["変更", "Browse", "更改", "變更", "변경", "Ändern", "Parcourir", "Sfoglia", "Cambiar"],
    ["インストールする人", "Install for", "安装对象", "安裝對象", "설치 대상", "Installieren für", "Installer pour", "Installa per", "Instalar para"],
    ["自分だけ", "Just me", "仅我自己", "僅限我自己", "나만", "Nur ich", "Moi uniquement", "Solo io", "Solo yo"],
    ["このPCの全員 (管理者権限)", "Everyone on this PC (admin)", "此电脑所有用户 (管理员)", "此電腦所有使用者 (系統管理員)", "이 PC의 모든 사용자 (관리자)", "Alle Nutzer (Admin)", "Tous les utilisateurs (admin)", "Tutti gli utenti (admin)", "Todos los usuarios (admin)"],
    ["デスクトップにショートカットを作る", "Create a desktop shortcut", "创建桌面快捷方式", "建立桌面捷徑", "바탕 화면에 바로 가기 만들기", "Desktop-Verknüpfung erstellen", "Créer un raccourci sur le Bureau", "Crea un collegamento sul desktop", "Crear un acceso directo en el escritorio"],
    ["いまの版を上書きします。設定と履歴は、そのまま残ります。", "This replaces the installed version. Your settings and history are kept.", "将覆盖当前版本。设置和历史记录会保留。", "將覆蓋目前的版本。設定和歷史記錄會保留。", "현재 버전을 덮어씁니다. 설정과 기록은 그대로 유지됩니다.", "Die installierte Version wird überschrieben. Einstellungen und Verlauf bleiben erhalten.", "Cette version remplace celle installée. Vos paramètres et votre historique sont conservés.", "Sostituisce la versione installata. Impostazioni e cronologia vengono mantenute.", "Esto reemplaza la versión instalada. Se conservan los ajustes y el historial."],
    ["設定と履歴は、ユーザーごとのフォルダ (AppData) に入り、更新しても残ります。", "Settings and history live in your AppData folder and survive updates.", "设置和历史记录保存在用户文件夹 (AppData) 中，更新后仍会保留。", "設定和歷史記錄儲存在使用者的 AppData 資料夾中，更新後仍會保留。", "설정과 기록은 사용자별 폴더(AppData)에 저장되며 업데이트해도 유지됩니다.", "Einstellungen und Verlauf liegen im Benutzerordner (AppData) und bleiben bei Updates erhalten.", "Les paramètres et l'historique sont stockés dans le dossier utilisateur (AppData) et conservés lors des mises à jour.", "Impostazioni e cronologia sono salvate nella cartella utente (AppData) e restano dopo gli aggiornamenti.", "Los ajustes y el historial se guardan en la carpeta de usuario (AppData) y se conservan al actualizar."],
    ["インストールを押すと、Windows の許可の画面が出ます。", "Windows will ask for permission when you press Install.", "点击“安装”后，Windows 会请求授权。", "按下「安裝」後，Windows 會要求授權。", "설치를 누르면 Windows 허용 화면이 표시됩니다.", "Windows fragt nach Berechtigung, wenn Sie auf „Installieren“ klicken.", "Windows demandera l'autorisation lorsque vous cliquerez sur Installer.", "Windows chiederà l'autorizzazione quando premi Installa.", "Windows pedirá permiso al pulsar Instalar."],
    ["インストール", "Install", "安装", "安裝", "설치", "Installieren", "Installer", "Installa", "Instalar"],
    ["閉じる", "Close", "关闭", "關閉", "닫기", "Schließen", "Fermer", "Chiudi", "Cerrar"],
    ["インストールしています…", "Installing…", "正在安装…", "正在安裝…", "설치하는 중…", "Installation läuft …", "Installation en cours…", "Installazione in corso…", "Instalando…"],
    ["削除しています…", "Removing…", "正在删除…", "正在刪除…", "삭제하는 중…", "Wird entfernt …", "Suppression en cours…", "Rimozione in corso…", "Eliminando…"],
    ["インストールが終わりました", "Installation complete", "安装完成", "安裝完成", "설치가 완료되었습니다", "Installation abgeschlossen", "Installation terminée", "Installazione completata", "Instalación completada"],
    ["さっそく、好きな動画や音楽を保存してみましょう", "Let's download your favorite videos and music", "来保存你喜欢的视频和音乐吧", "來儲存你喜歡的影片和音樂吧", "좋아하는 동영상과 음악을 저장해 보세요", "Speichern Sie jetzt Ihre Lieblingsvideos und -musik", "Enregistrez dès maintenant vos vidéos et musiques préférées", "Salva subito i tuoi video e la tua musica preferiti", "Guarda ya tus vídeos y música favoritos"],
    ["「既定のアプリ」を開いて m3imdl を選ぶ", "Open Default apps to choose m3imdl", "打开“默认应用”并选择 m3imdl", "開啟「預設應用程式」並選擇 m3imdl", "기본 앱을 열어 m3imdl 선택", "Standard-Apps öffnen und m3imdl wählen", "Ouvrir Applications par défaut pour choisir m3imdl", "Apri App predefinite per scegliere m3imdl", "Abrir Aplicaciones predeterminadas para elegir m3imdl"],
    ["起動する", "Launch", "启动", "啟動", "실행", "Starten", "Lancer", "Avvia", "Iniciar"],
    ["インストールできませんでした", "Could not install", "无法安装", "無法安裝", "설치하지 못했습니다", "Installation fehlgeschlagen", "Échec de l'installation", "Installazione non riuscita", "No se pudo instalar"],
    ["もどる", "Back", "返回", "返回", "뒤로", "Zurück", "Retour", "Indietro", "Atrás"],
    ["{} を削除します", "Remove {}", "删除 {}", "刪除 {}", "{} 제거", "{} entfernen", "Supprimer {}", "Rimuovi {}", "Eliminar {}"],
    ["設定・履歴・キャッシュも削除する", "Also delete settings, history and caches", "同时删除设置、历史记录和缓存", "同時刪除設定、歷史記錄和快取", "설정·기록·캐시도 삭제", "Auch Einstellungen, Verlauf und Caches löschen", "Supprimer aussi les paramètres, l'historique et le cache", "Elimina anche impostazioni, cronologia e cache", "Eliminar también ajustes, historial y caché"],
    ["このPCの全員向けに入っています。", "Installed for everyone on this PC.", "已为此电脑的所有用户安装。", "已為此電腦的所有使用者安裝。", "이 PC의 모든 사용자용으로 설치되어 있습니다.", "Für alle Nutzer dieses PCs installiert.", "Installé pour tous les utilisateurs de ce PC.", "Installato per tutti gli utenti di questo PC.", "Instalado para todos los usuarios de este PC."],
    ["アンインストールを押すと、Windows の許可の画面が出ます。", "Windows will ask for permission when you press Uninstall.", "点击“卸载”后，Windows 会请求授权。", "按下「解除安裝」後，Windows 會要求授權。", "제거를 누르면 Windows 허용 화면이 표시됩니다.", "Windows fragt nach Berechtigung, wenn Sie auf „Deinstallieren“ klicken.", "Windows demandera l'autorisation lorsque vous cliquerez sur Désinstaller.", "Windows chiederà l'autorizzazione quando premi Disinstalla.", "Windows pedirá permiso al pulsar Desinstalar."],
    ["アンインストール", "Uninstall", "卸载", "解除安裝", "제거", "Deinstallieren", "Désinstaller", "Disinstalla", "Desinstalar"],
    ["キャンセル", "Cancel", "取消", "取消", "취소", "Abbrechen", "Annuler", "Annulla", "Cancelar"],
    ["削除しました", "Removed", "已删除", "已刪除", "삭제되었습니다", "Entfernt", "Supprimé", "Rimosso", "Eliminado"],
    ["ご利用ありがとうございました。", "Thank you for using m3imdl.", "感谢使用 m3imdl。", "感謝使用 m3imdl。", "m3imdl를 이용해 주셔서 감사합니다.", "Danke, dass Sie m3imdl verwendet haben.", "Merci d'avoir utilisé m3imdl.", "Grazie per aver usato m3imdl.", "Gracias por usar m3imdl."],
    ["削除できませんでした", "Could not remove", "无法删除", "無法刪除", "삭제하지 못했습니다", "Entfernen fehlgeschlagen", "Échec de la suppression", "Rimozione non riuscita", "No se pudo eliminar"],
    ["「既定のアプリ」に登録しています", "Registering file types", "正在注册文件类型", "正在登錄檔案類型", "파일 형식을 등록하는 중", "Dateitypen werden registriert", "Enregistrement des types de fichiers", "Registrazione dei tipi di file", "Registrando tipos de archivo"],
    ["利用規約", "Terms of Use", "使用条款", "使用條款", "이용 약관", "Nutzungsbedingungen", "Conditions d'utilisation", "Termini di utilizzo", "Términos de uso"],
    ["同意してインストール", "Agree and install", "同意并安装", "同意並安裝", "동의하고 설치", "Zustimmen und installieren", "Accepter et installer", "Accetta e installa", "Aceptar e instalar"],
    ["同意してアップデート", "Agree and update", "同意并更新", "同意並更新", "동의하고 업데이트", "Zustimmen und aktualisieren", "Accepter et mettre à jour", "Accetta e aggiorna", "Aceptar y actualizar"],
    ["mashiro3.com を開く", "Visit mashiro3.com", "访问 mashiro3.com", "前往 mashiro3.com", "mashiro3.com 열기", "mashiro3.com öffnen", "Ouvrir mashiro3.com", "Apri mashiro3.com", "Abrir mashiro3.com"],
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rows_are_consistent() {
        for r in TABLE {
            let n = r[0].matches("{}").count();
            for s in r.iter() {
                assert_eq!(s.matches("{}").count(), n, "{}", r[0]);
                assert!(!s.is_empty());
            }
        }
    }
}
