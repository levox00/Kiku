// .NET Framework 4.8, per-user install. Only the embedded application files are replaced.
using System;
using System.IO;
using System.IO.Compression;
using System.Diagnostics;
using System.Reflection;
using System.Collections.Generic;
using System.Linq;
using System.Windows.Forms;

class KikuSetup {
    const string title = "Kiku Studio";
    const string marker = @"setup\installed-package.txt";
    const string studio = @"control\target\debug\kiku-studio.exe";
    static string root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", title);
    static bool quiet, noShortcut, noStart, models, upgrade;
    static string migrateFrom;
    static string At(string directory, string relative) { return Path.Combine(directory, relative); }
    static string Quote(string s) { return "\"" + s + "\""; }

    static void RunSetup(string dir, string args, bool installModels) {
        var shell = At(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe");
        var p = new ProcessStartInfo(shell, "-NoProfile -ExecutionPolicy Bypass -File " + args) {
            WorkingDirectory=dir, UseShellExecute=false, CreateNoWindow=quiet
        };
        p.EnvironmentVariables["KIKU_INSTALL_NERVE"] = installModels ? "1" : "0";
        p.EnvironmentVariables["HARU_INSTALL_TORCH"] = "0";
        using(var task = Process.Start(p)) {
            task.WaitForExit();
            if(task.ExitCode != 0) throw new Exception("Dependency setup failed. Check Node.js, npm, FFmpeg and your NVIDIA driver, then run Setup again.");
        }
    }

    static void Profile(string dir) {
        // Always run the bundled script with the freshly located Node runtime.
        // Paths are data, never interpolated into PowerShell commands.
        var command = "& (Get-Content -Raw setup/tools.json | ConvertFrom-Json).node setup/studio-profile.mjs " +
            (migrateFrom==null ? "backup $env:KIKU_DEST" : "migrate $env:KIKU_FROM $env:KIKU_DEST") +
            "; exit $LASTEXITCODE";
        var shell = At(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe");
        var p = new ProcessStartInfo(shell, "-NoProfile -NonInteractive -Command " + Quote("$ErrorActionPreference='Stop'; "+command)) {
            WorkingDirectory=dir, UseShellExecute=false, CreateNoWindow=quiet
        };
        p.EnvironmentVariables["KIKU_DEST"]=migrateFrom==null ? root : dir;
        if(migrateFrom!=null)p.EnvironmentVariables["KIKU_FROM"]=migrateFrom;
        using(var task=Process.Start(p)) {
            task.WaitForExit();
            if(task.ExitCode!=0) throw new Exception("Profile check failed. Close both installations and check the source profile, available space and database integrity.");
        }
    }

    static void Install(string stage, string backup, bool existing) {
        string[] files = Directory.GetFiles(stage, "*", SearchOption.AllDirectories)
            .Select(f=>f.Substring(stage.Length+1)).ToArray();
        if(!File.Exists(At(stage,studio)) || !File.Exists(At(stage,marker)) ||
           !File.Exists(At(stage,@"setup\studio-update.mjs")) ||
           !File.Exists(At(stage,@"setup\studio-profile.mjs")) ||
           !File.Exists(At(stage,@"bot\target\release\kiku-bot.exe")) ||
           !File.Exists(At(stage,@"Brain_Cascade_Starter\target\release\brain-cascade.exe")))
            throw new Exception("The installer payload is incomplete.");
        if(existing) {
            Version current = Version.Parse(File.ReadAllText(At(root,marker)).Trim());
            Version next = Version.Parse(File.ReadAllText(At(stage,marker)).Trim());
            if(current>next) throw new Exception("A newer Kiku Studio is already installed.");
        }
        // On upgrades the live profile and model directories stay in place.
        RunSetup(stage, @"setup\install.ps1 -Packaged -NoShortcut", false);
        if(migrateFrom!=null) {
            // A new installation is only made visible after its import verifies.
            Profile(stage);
            if(Directory.Exists(root)) {
                if(Directory.EnumerateFileSystemEntries(root).Any())throw new Exception("Import requires an empty directory.");
                Directory.Move(root,backup);
            }
            try { Directory.Move(stage,root); }
            catch {
                if(Directory.Exists(backup))Directory.Move(backup,root);
                throw;
            }
            return;
        }
        if(existing) Profile(stage);
        var moves = new Stack<Action>();
        try {
            foreach(var name in files.Concat(new[]{@"setup\tools.json","node_modules"})) {
                string dest=At(root,name), source=At(stage,name), old=At(backup,name);
                bool folder=name=="node_modules";
                if(name==@"setup\tools.json" && existing && File.Exists(dest)) continue;
                Directory.CreateDirectory(Path.GetDirectoryName(dest));
                if(File.Exists(dest)||Directory.Exists(dest)) {
                    Directory.CreateDirectory(Path.GetDirectoryName(old));
                    if(folder) Directory.Move(dest,old); else File.Move(dest,old);
                    moves.Push(()=>{if(folder) Directory.Move(old,dest); else File.Move(old,dest);});
                }
                if(folder) Directory.Move(source,dest); else File.Move(source,dest);
                moves.Push(()=>{if(folder) Directory.Move(dest,source); else File.Move(dest,source);});
            }
            if(!File.Exists(At(root,".env"))) File.Copy(At(root,".env.example"),At(root,".env"));
        } catch {
            while(moves.Count!=0) moves.Pop()();
            throw;
        }
    }

    [STAThread]
    static int Main(string[] args) {
        try {
            quiet = args.Contains("--quiet");
            upgrade = args.Contains("--update");
            noShortcut = args.Contains("--no-shortcut");
            noStart = args.Contains("--no-start");
            int idx=Array.IndexOf(args,"--dir");
            if(idx>=0) root=Path.GetFullPath(args[idx+1]);
            int from=Array.IndexOf(args,"--migrate-from");
            if(from>=0)migrateFrom=Path.GetFullPath(args[from+1]);
            if(!Environment.Is64BitOperatingSystem || !Path.IsPathRooted(root)) return 2;
            if(Directory.Exists(At(root,".git"))||File.Exists(At(root,".git")))
                throw new Exception("Install outside of a Git checkout.");
            bool existing = File.Exists(At(root,marker));
            if(existing && migrateFrom!=null)throw new Exception("Import requires a new installation. Existing profiles cannot be overwritten.");
            if(!existing && (upgrade || (Directory.Exists(root) && Directory.EnumerateFileSystemEntries(root).Any())))
                throw new Exception("Choose an empty directory or a Kiku Studio installation.");
            if(!quiet) {
                if(existing) {
                    if(MessageBox.Show("Update Kiku Studio in "+root+"?\nClose Studio first. Your settings and models will be kept.",title,MessageBoxButtons.OKCancel)!=DialogResult.OK) return 1;
                } else {
                    if(migrateFrom==null) {
                        var import=MessageBox.Show("Import your Brain, voices, settings and credentials from a trusted local Kiku folder?\nModel and runtime folders will be linked. Keep the original folder in place.\n\nChoose No for a fresh profile.",title,MessageBoxButtons.YesNoCancel,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2);
                        if(import==DialogResult.Cancel)return 1;
                        if(import==DialogResult.Yes)using(var picker=new FolderBrowserDialog()){
                            picker.Description="Select the old Kiku folder containing data and setup. Close the old Studio first.";
                            picker.ShowNewFolderButton=false;
                            if(picker.ShowDialog()!=DialogResult.OK)return 1;
                            migrateFrom=picker.SelectedPath;
                        }
                    }
                    string prompt="Install Kiku Studio in "+root+"?\n\nSetup needs internet access and may install Node.js and FFmpeg via WinGet.";
                    if(migrateFrom!=null){
                        if(MessageBox.Show(prompt+"\n\nImport from "+migrateFrom+"?",title,MessageBoxButtons.OKCancel)!=DialogResult.OK)return 1;
                    }else{
                        var choice=MessageBox.Show(prompt+"\n\nDownload the voice models and CUDA runtimes now? Models take about 9.9 GB plus Python and CUDA dependencies.\n\nYes = include models\nNo = install Studio only\nCancel = exit setup", title, MessageBoxButtons.YesNoCancel, MessageBoxIcon.Question, MessageBoxDefaultButton.Button2);
                        if(choice==DialogResult.Cancel)return 1;
                        models=choice==DialogResult.Yes;
                    }
                }
            }
            string parent=Path.GetDirectoryName(root);
            if(existing && Process.GetProcessesByName("kiku-studio").Any(p=>{
                try { return String.Equals(p.MainModule.FileName,At(root,studio),StringComparison.OrdinalIgnoreCase); }
                catch { return false; }
            })) throw new Exception("Close Kiku Studio before updating.");
            Directory.CreateDirectory(parent);
            string stage=At(parent,"Kiku-stage-"+Guid.NewGuid().ToString("N"));
            string backup=At(parent,"Kiku-old-"+Guid.NewGuid().ToString("N"));
            Console.WriteLine("Installing Kiku Studio ...");
            using(var mutex=new System.Threading.Mutex(false,@"Local\KikuStudioInstaller")) {
                if(!mutex.WaitOne(0)) throw new Exception("Another installation is running.");
                try {
                    using(var resource=Assembly.GetExecutingAssembly().GetManifestResourceStream("studio.zip"))
                    using(var archive=new ZipArchive(resource,ZipArchiveMode.Read))
                        archive.ExtractToDirectory(stage);
                    Install(stage,backup,existing);
                } finally {
                    mutex.ReleaseMutex();
                }
            }
            // Only unique installer-owned staging folders are eligible for cleanup.
            foreach(var dir in new[]{stage,backup}) {
                try { if(Directory.Exists(dir)) Directory.Delete(dir,migrateFrom==null); }
                catch(IOException) { Console.WriteLine("Retained staging files in "+dir); }
            }
            if(!noShortcut) RunSetup(root,@"setup\start-menu.ps1",false);
            if(models) RunSetup(root,@"setup\install.ps1 -Packaged -ModelsOnly",true);
            if(!noStart) Process.Start(new ProcessStartInfo(At(root,studio)){WorkingDirectory=root});
            Console.WriteLine("Installed Kiku Studio.");
            return 0;
        } catch(Exception error) {
            Console.Error.WriteLine(error.Message);
            if(!quiet || upgrade)MessageBox.Show(error.Message,title,MessageBoxButtons.OK,MessageBoxIcon.Error);
            return 1;
        }
    }
}
