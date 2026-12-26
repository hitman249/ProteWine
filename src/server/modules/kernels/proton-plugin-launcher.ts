import Utils from '../../helpers/utils';
import type FileSystem from '../file-system';

/** Каталог prefix-only обвязки для восстановления DLL после Proton setup_prefix. */
export const PROTON_PLUGIN_ROOT_WIN: string = 'C:\\ProgramData\\ProteWine';
export const PROTON_RESTORE_DIR_NAME: string = 'restore';
export const PROTON_LAUNCH_SCRIPT_NAME: string = 'plugin-launch.vbs';
export const PROTON_DEFAULT_COMMAND_FILE_NAME: string = 'launch-command.txt';

export type ProtonRestoreEntry = {
  /** Путь к сохранённой копии DLL внутри prefix (Windows-путь). */
  source: string,
  /** Куда её нужно вернуть перед запуском игры (Windows-путь). */
  destination: string,
};

export function getProtonPluginRootHost(driveC: string): string {
  return `${driveC}/ProgramData/ProteWine`;
}

export function getProtonRestoreDirHost(driveC: string): string {
  return `${getProtonPluginRootHost(driveC)}/${PROTON_RESTORE_DIR_NAME}`;
}

export function getProtonRestoreManifestHost(driveC: string, name: string): string {
  return `${getProtonRestoreDirHost(driveC)}/${name}.txt`;
}

export function getProtonLaunchScriptHost(driveC: string): string {
  return `${getProtonPluginRootHost(driveC)}/${PROTON_LAUNCH_SCRIPT_NAME}`;
}

export function getProtonLaunchScriptWin(): string {
  return `${PROTON_PLUGIN_ROOT_WIN}\\${PROTON_LAUNCH_SCRIPT_NAME}`;
}

export function getProtonDefaultCommandFileWin(): string {
  return `${PROTON_PLUGIN_ROOT_WIN}\\${PROTON_DEFAULT_COMMAND_FILE_NAME}`;
}

/** Хостовый Unix-путь в Windows-путь через Z:, доступный внутри контейнера. */
export function hostPathToZWinePath(hostPath: string): string {
  return `Z:${hostPath.replace(/\//g, '\\')}`;
}

/**
 * Proton при каждом `run` перезаписывает/удаляет системные DLL (DXVK, VKD3D,
 * NVAPI, ddraw) в prefix. Поэтому плагины хранят копии своих DLL в prefix и
 * список `source|destination`, а этот VBS-скрипт выполняется после setup_prefix
 * перед самой игрой: возвращает DLL на место и запускает исходную команду.
 *
 * WSH здесь используется потому, что wscript.exe — GUI-приложение Wine: он
 * не создаёт лишнее консольное окно conhost, в отличие от cmd.exe/start.exe.
 * Строка команды читается из UTF-16LE файла, чтобы не терять не-ASCII пути.
 */
const PROTON_LAUNCH_VBS: string = [
  'On Error Resume Next',
  'Dim fso, shell, restoreDir, file, stream, line, parts',
  'Dim commandFile, commandText, exitCode, runResult',
  'Set fso = CreateObject("Scripting.FileSystemObject")',
  'Set shell = CreateObject("WScript.Shell")',
  'If WScript.Arguments.Count < 1 Then WScript.Quit 2',
  'commandFile = WScript.Arguments(0)',
  'restoreDir = "C:\\ProgramData\\ProteWine\\restore"',
  'If fso.FolderExists(restoreDir) Then',
  '  For Each file In fso.GetFolder(restoreDir).Files',
  '    If LCase(fso.GetExtensionName(file.Name)) = "txt" Then',
  '      Set stream = file.OpenAsTextStream(1)',
  '      Do While Not stream.AtEndOfStream',
  '        line = Trim(Replace(Replace(stream.ReadLine, Chr(13), ""), Chr(10), ""))',
  '        If InStr(line, "|") > 0 Then',
  '          parts = Split(line, "|", 2)',
  '          If fso.FileExists(parts(0)) Then fso.CopyFile parts(0), parts(1), True',
  '        End If',
  '      Loop',
  '      stream.Close',
  '    End If',
  '  Next',
  'End If',
  'If Not fso.FileExists(commandFile) Then WScript.Quit 3',
  'Set stream = fso.OpenTextFile(commandFile, 1, False, -1)',
  'commandText = Trim(Replace(Replace(stream.ReadAll, Chr(13), ""), Chr(10), ""))',
  'stream.Close',
  'If Len(commandText) = 0 Then WScript.Quit 4',
  'Err.Clear',
  'exitCode = 1',
  'runResult = shell.Run(commandText, 1, True)',
  'If Err.Number = 0 And Not IsEmpty(runResult) Then exitCode = CLng(runResult)',
  'WScript.Quit exitCode',
  '',
].join('\r\n');

export async function ensureProtonLaunchScript(fs: FileSystem, driveC: string): Promise<void> {
  const scriptHost: string = getProtonLaunchScriptHost(driveC);
  await fs.mkdir(fs.dirname(scriptHost));
  await fs.filePutContents(scriptHost, PROTON_LAUNCH_VBS);
}

export async function writeProtonRestoreManifest(
  fs: FileSystem,
  driveC: string,
  name: string,
  entries: ProtonRestoreEntry[],
): Promise<void> {
  await ensureProtonLaunchScript(fs, driveC);
  await fs.mkdir(getProtonRestoreDirHost(driveC));
  const lines: string[] = entries.map(
    (entry: ProtonRestoreEntry): string => `${entry.source}|${entry.destination}`,
  );
  await fs.filePutContents(getProtonRestoreManifestHost(driveC, name), `${lines.join('\n')}\n`);
}

export async function removeProtonRestoreManifest(fs: FileSystem, driveC: string, name: string): Promise<void> {
  await fs.rm(getProtonRestoreManifestHost(driveC, name));
}

export async function hasProtonRestoreManifests(fs: FileSystem, driveC: string): Promise<boolean> {
  const restoreDir: string = getProtonRestoreDirHost(driveC);

  if (!await fs.isDirectory(restoreDir)) {
    return false;
  }

  const manifests: string[] = await fs.glob(`${restoreDir}/*.txt`);

  return manifests.length > 0;
}

/**
 * Если в prefix есть restore-манифесты плагинов, сохраняет команду запуска
 * в UTF-16LE и возвращает команду Proton `run` для VBS-обёртки. Иначе
 * возвращает `undefined`, и Proton запускает игру штатно.
 */
export async function wrapProtonPluginLaunch(
  fs: FileSystem,
  driveC: string,
  targetCommand: string,
  launchFileHost?: string,
): Promise<string | undefined> {
  if (!await hasProtonRestoreManifests(fs, driveC)) {
    return undefined;
  }

  await ensureProtonLaunchScript(fs, driveC);

  let commandHost: string;
  let commandWin: string;

  if (launchFileHost) {
    commandHost = launchFileHost;
    commandWin = hostPathToZWinePath(launchFileHost);
  } else {
    commandHost = `${getProtonPluginRootHost(driveC)}/${PROTON_DEFAULT_COMMAND_FILE_NAME}`;
    commandWin = getProtonDefaultCommandFileWin();
  }

  await fs.mkdir(fs.dirname(commandHost));
  await fs.filePutContents(commandHost, await Utils.encode(targetCommand, 'utf-16'));

  return `wscript //B //Nologo "${getProtonLaunchScriptWin()}" "${commandWin}"`;
}
