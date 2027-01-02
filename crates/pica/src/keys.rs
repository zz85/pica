//! Every shortcut and menu.

use crate::{lock, system, upscale, views::Arrangement, window::*};
use gpui::{Action, KeyBinding, Menu, MenuItem};
use pica_library::{Auto, Flag, HAS_AMAZON, HAS_CLOUDS, HAS_VIDEOS, TRASH, Upscaler};

/// Keys work in the places named last: the grid, an open photo, or anywhere
/// that nothing is being typed or asked.
pub fn keys() -> Vec<KeyBinding> {
    macro_rules! keys {
        ($($place:expr => { $($key:literal $action:expr;)* })*) => {
            vec![$($(
                is_here(&$action).then(|| KeyBinding::new(system::key($key), $action, $place)),
            )*)*]
        };
    }
    let all = keys! {
        None => {
            "cmd-q" Quit;
            "escape" Back;
        }
        Some("dialog || cropping") => {
            "enter" Done;
        }
        // A sign-in is pasted there.
        Some("dialog") => {
            "cmd-v" PasteEdits;
        }
        Some("grid || photo || stats || collage || dialog") => {
            "f10" ShowMenu;
        }
        Some("homes") => {
            "up" Up;
            "down" Down;
            "left" Left;
            "right" Right;
            "v" NextArrangement;
            "1" Choose(1);
            "2" Choose(2);
            "3" Choose(3);
            "4" Choose(4);
            "5" Choose(5);
            "6" Choose(6);
            "7" Choose(7);
            "8" Choose(8);
            "9" Choose(9);
        }
        Some("stats") => {
            "left" Left;
            "right" Right;
        }
        Some("shelf") => {
            "left" Left;
            "right" Right;
            "up" Up;
            "down" Down;
            "n" MakeCollage;
            "backspace" TakeOut;
            "cmd-z" UndoCollage;
            "j" ShowSavedCollage;
        }
        Some("play") => {
            "space" PauseShow;
            "left" PreviousPhoto;
            "right" NextPhoto;
            "up" Slower;
            "down" Faster;
            "home" First;
            "end" Last;
            "pageup" PageUp;
            "pagedown" PageDown;
            "e" NextEffect;
            "shift-e" PreviousEffect;
            "s" Shuffle;
            "d" ToggleDepth;
            "w" ShowWall;
            "f" FullScreen;
            "v" SaveShow;
            "m" ToggleMusic;
            "shift-m" ChooseMusic;
            "enter" Open;
        }
        Some("collage") => {
            "enter" SaveCollage;
            "cmd-s" SaveCollage;
            "cmd-shift-s" SaveCollageTo;
            "cmd-shift-e" SaveCollageTo;
            "cmd-r" ShowInFinder;
            "j" ShowSavedCollage;
            "s" ShuffleCollage;
            "v" NextKind;
            "p" NextPage;
            "x" TurnPage;
            "b" NextPaper;
            "t" NameCollage;
            "a" AddPhotos;
            "backspace" TakeOut;
            "n" NamePageSize;
            "o" NextBorder;
            "d" ToggleShadow;
            "w" NextCaptions;
            "i" PickColor;
            "g" UseAsBackground;
            "l" MakeLarge;
            "f" ToFront;
            "shift-f" ToBack;
            "[" TurnLeft;
            "]" TurnRight;
            "-" Smaller;
            "=" Larger;
            "+" Larger;
            "right" MoreSpace;
            "left" LessSpace;
            "up" Rounder;
            "down" LessRound;
            "cmd-z" UndoCollage;
            "cmd-shift-z" RedoCollage;
        }
        // Only what leads to more photos, and nothing that changes those chosen.
        Some("gathering") => {
            "enter" Done;
            "cmd-a" SelectAll;
            "cmd-0" ShowEverything;
            "cmd-1" ShowLibrary;
            "cmd-]" NextSource;
            "cmd-[" PreviousSource;
            "cmd-=" ZoomIn;
            "cmd-+" ZoomIn;
            "cmd--" ZoomOut;
            "v" NextArrangement;
            "z" ShowAllOfIt;
            "o" TurnAround;
            "y" SkipGaps;
            "g" ShowThings;
            "shift-p" ShowPeople;
            "s" ToggleStack;
            "cmd-f" Search;
            "/" Search;
            "home" First;
            "end" Last;
            "cmd-up" First;
            "cmd-down" Last;
            "pageup" PageUp;
            "pagedown" PageDown;
            "shift-left" ExtendLeft;
            "shift-right" ExtendRight;
            "shift-up" ExtendUp;
            "shift-down" ExtendDown;
        }
        Some("grid || play || (photo && !cropping)") => {
            "cmd-enter" Play;
            "cmd-shift-enter" SaveShow;
            "shift-w" ShowWall;
            "p" Decide(Flag::Pick);
            "x" Decide(Flag::Reject);
            "u" Decide(Flag::Undecided);
            "0" Stars(0);
            "1" Stars(1);
            "2" Stars(2);
            "3" Stars(3);
            "4" Stars(4);
            "5" Stars(5);
        }
        Some("grid || photo || stats") => {
            "t" Statistics;
            "`" ToggleConsole;
        }
        Some("grid || photo") => {
            "cmd-," Settings;
            "shift-t" OnThisDay;
            "cmd-shift-u" CheckForUpdates;
            "cmd-o" LookAtFolder;
            "cmd-k" Keep;
            "cmd-w" CloseSource;
            "cmd-1" ShowLibrary;
            "cmd-]" NextSource;
            "cmd-[" PreviousSource;
            "cmd-shift-a" ConnectAmazon;
            "cmd-shift-g" ConnectGoogle;
            "cmd-shift-i" ConnectICloud;
            "i" Info;
            "cmd-a" SelectAll;
            "cmd-d" Download;
            "cmd-shift-d" DownloadTo;
            "cmd-u" Upload;
            "cmd-shift-l" CopyLink;
            "cmd-alt-l" ShareLink;
            "cmd-alt-shift-l" StopSharing;
            "j" ShowIn;
            "n" MoreLikeThis;
            "shift-n" NamePerson;
            "d" Describe;
            "shift-m" ShowOnMap;
            "q" Collect;
            "shift-q" ShowTray;
            "cmd-r" ShowInFinder;
            "cmd-=" ZoomIn;
            "cmd-+" ZoomIn;
            "cmd--" ZoomOut;
            "e" ToggleEdit;
            "shift-e" Upscale;
            "r" Crop;
            "a" AutoEnhance;
            "alt-b" AutoBrightness;
            "alt-c" AutoContrast;
            "alt-o" AutoColor;
            "[" RotateLeft;
            "]" RotateRight;
            "m" Mirror;
            "cmd-c" CopyPhotos;
            "cmd-v" PasteEdits;
            "cmd-shift-v" PasteSome;
            "cmd-backspace" ResetEdits;
            "cmd-z" Undo;
            "cmd-shift-z" Redo;
            "cmd-shift-e" Export;
            "cmd-shift-backspace" TrashRejected;
            "k" KeepSuggested;
        }
        Some("grid") => {
            "cmd-0" ShowEverything;
            "v" NextArrangement;
            "z" ShowAllOfIt;
            "o" TurnAround;
            "y" SkipGaps;
            "g" ShowThings;
            "shift-p" ShowPeople;
            "cmd-f" Search;
            "/" Search;
            "w" Places;
            "cmd-l" SamePhoto;
            "shift-x" CleanUp;
            "cmd-shift-x" RejectAll;
            "shift-b" SuggestAlbums;
            "cmd-shift-p" AutoPick;
            "tab" NextSuggestions;
            "shift-tab" PreviousSuggestions;
            "l" LookAtEverything;
            "enter" Open;
            "space" Open;
            "home" First;
            "end" Last;
            "cmd-up" First;
            "cmd-down" Last;
            "pageup" PageUp;
            "pagedown" PageDown;
            "left" Left;
            "right" Right;
            "up" Up;
            "down" Down;
            "shift-left" ExtendLeft;
            "shift-right" ExtendRight;
            "shift-up" ExtendUp;
            "shift-down" ExtendDown;
        }
        Some("photo") => {
            "g" CloseSource;
            "v" ToggleStrip;
            "cmd-0" WholePhoto;
            "z" ActualSize;
            "\\" ShowOriginal;
            "|" SplitView;
            "shift-\\" SplitView;
            "y" SideBySide;
            "cmd-s" SaveLook;
            "up" More;
            "down" Less;
            "shift-up" MuchMore;
            "shift-down" MuchLess;
        }
        Some("grid || (photo && !cropping)") => {
            "c" ComparePhotos;
            "s" ToggleStack;
            "shift-s" ToggleStacks;
            "shift-c" MakeCollage;
            "cmd-shift-c" ShowCollages;
            "f" Favorite;
            "h" Hide;
            "shift-h" ShowHidden;
            "b" AddToAlbum;
            "backspace" Discard;
            "shift-backspace" Recover;
            // The keys for judging photos show only those like that.
            "alt-p" ShowOnly(Flag::Pick);
            "alt-x" ShowOnly(Flag::Reject);
            "alt-shift-p" ShowAuto(Auto::Best);
            "alt-shift-x" ShowAuto(Auto::Rejects);
            "alt-u" ShowOnly(Flag::Undecided);
            "alt-e" ShowEdited;
            "alt-0" ShowAll;
            "alt-1" ShowStars(1);
            "alt-2" ShowStars(2);
            "alt-3" ShowStars(3);
            "alt-4" ShowStars(4);
            "alt-5" ShowStars(5);
        }
        Some("photo && cropping") => {
            "x" SwapShape;
        }
        Some("photo && !cropping") => {
            "space" CloseSource;
            "enter" CloseSource;
            "l" PlayClip;
            "o" LookAround;
            "shift-o" TinyPlanet;
            "shift-f" ChooseFocus;
            "left" PreviousPhoto;
            "right" NextPhoto;
        }
        Some("video") => {
            "space" PlayVideo;
            "alt-left" SkipBack;
            "alt-right" SkipOn;
            // There's nothing to mirror.
            "m" ToggleSound;
        }
    };
    all.into_iter().flatten().collect()
}

/// Whether this system has what it takes. What it doesn't have is offered nowhere.
fn is_here(action: &dyn Action) -> bool {
    let is = |others: &[&dyn Action]| others.iter().any(|other| action.partial_eq(*other));
    let needs_videos: [&dyn Action; 7] = [
        &SaveShow,
        &ToggleMusic,
        &ChooseMusic,
        &PlayClip,
        &SkipBack,
        &SkipOn,
        &ToggleSound,
    ];
    let needs_clouds: [&dyn Action; 9] = [
        &ConnectGoogle,
        &ConnectICloud,
        &Favorite,
        &Hide,
        &Recover,
        &Upload,
        &CopyLink,
        &Download,
        &DownloadTo,
    ];
    (HAS_VIDEOS || !is(&needs_videos))
        && (HAS_CLOUDS || !is(&needs_clouds))
        // Those in cloud libraries can at least be opened in another app.
        && (HAS_VIDEOS || HAS_CLOUDS || !is(&[&PlayVideo]))
        && (HAS_AMAZON || !is(&[&ConnectAmazon, &ShareLink, &StopSharing]))
        // Nobody should hide what they couldn't find again.
        && (lock::ASKS || !is(&[&ShowHidden, &Hide]))
        && (!system::HAS_MENU_BAR || !is(&[&ShowMenu]))
}

/// The same menu without what isn't here, and without lines that divide nothing.
fn only_here(mut menu: Menu) -> Option<Menu> {
    let mut items: Vec<MenuItem> = Vec::new();
    for item in menu.items {
        let item = match item {
            MenuItem::Action { ref action, .. } if !is_here(&**action) => continue,
            MenuItem::Submenu(inner) => match only_here(inner) {
                Some(inner) => MenuItem::Submenu(inner),
                None => continue,
            },
            MenuItem::Separator if matches!(items.last(), None | Some(MenuItem::Separator)) => {
                continue;
            }
            item => item,
        };
        items.push(item);
    }
    items.pop_if(|last| matches!(last, MenuItem::Separator));
    menu.items = items;
    (!menu.items.is_empty()).then_some(menu)
}

pub fn menus() -> Vec<Menu> {
    let with = |how| MenuItem::action(upscale::name(how), UpscaleWith(how));
    let all = vec![
        Menu::new("Pica").items([
            MenuItem::action("Settings…", Settings),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Quit Pica", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Look at Folder…", LookAtFolder),
            MenuItem::action("Connect Amazon Photos", ConnectAmazon),
            MenuItem::action("Connect Google Photos", ConnectGoogle),
            MenuItem::action("Connect iCloud Photos", ConnectICloud),
            MenuItem::separator(),
            MenuItem::action("Keep in Library", Keep),
            MenuItem::action("Close", CloseSource),
            MenuItem::separator(),
            MenuItem::action("Export…", Export),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", Undo),
            MenuItem::action("Redo", Redo),
            MenuItem::separator(),
            MenuItem::action("Copy", CopyPhotos),
            MenuItem::action("Paste Edits", PasteEdits),
            MenuItem::action("Paste Some Edits…", PasteSome),
            MenuItem::action("Back to the Original", ResetEdits),
            MenuItem::separator(),
            MenuItem::action("Select All", SelectAll),
            MenuItem::action("Deselect", Deselect),
            MenuItem::separator(),
            MenuItem::action("Search", Search),
        ]),
        Menu::new("Photo").items([
            MenuItem::action("Pick", Decide(Flag::Pick)),
            MenuItem::action("Reject", Decide(Flag::Reject)),
            MenuItem::action("Undecided", Decide(Flag::Undecided)),
            MenuItem::submenu(Menu::new("Stars").items([
                MenuItem::action("None", Stars(0)),
                MenuItem::action("★", Stars(1)),
                MenuItem::action("★★", Stars(2)),
                MenuItem::action("★★★", Stars(3)),
                MenuItem::action("★★★★", Stars(4)),
                MenuItem::action("★★★★★", Stars(5)),
            ])),
            MenuItem::action(format!("Move Rejected to {TRASH}…"), TrashRejected),
            MenuItem::submenu(Menu::new("Suggestions").items([
                MenuItem::action("Pick All That's Suggested", AutoPick),
                MenuItem::action("Reject What's Suggested in This Group", CleanUp),
                MenuItem::action("Reject All That's Suggested", RejectAll),
                MenuItem::action("Keep, and Never Suggest Again", KeepSuggested),
                MenuItem::action("Next Suggestions", NextSuggestions),
                MenuItem::action("Previous Suggestions", PreviousSuggestions),
                MenuItem::action("Look at Everything", LookAtEverything),
            ])),
            MenuItem::action("These Are the Same Photo", SamePhoto),
            MenuItem::separator(),
            MenuItem::action("Adjust", ToggleEdit),
            MenuItem::submenu(Menu::new("Auto").items([
                MenuItem::action("Everything", AutoEnhance),
                MenuItem::action("Brightness", AutoBrightness),
                MenuItem::action("Contrast", AutoContrast),
                MenuItem::action("Color", AutoColor),
            ])),
            MenuItem::submenu(Menu::new("Upscale").items([
                MenuItem::action("Upscale, or Undo That", Upscale),
                MenuItem::separator(),
                with(Upscaler::Restore),
                with(Upscaler::RestoreMore),
                with(Upscaler::Careful),
            ])),
            MenuItem::action("Crop & Straighten", Crop),
            MenuItem::action("Choose What's in Focus", ChooseFocus),
            MenuItem::action("Rotate Left", RotateLeft),
            MenuItem::action("Rotate Right", RotateRight),
            MenuItem::action("Mirror", Mirror),
            MenuItem::action("Save as a Look…", SaveLook),
            MenuItem::separator(),
            MenuItem::action("Collage…", MakeCollage),
            MenuItem::action("Put in the Tray, or Take Out", Collect),
            MenuItem::action("Download", Download),
            MenuItem::action("Download to…", DownloadTo),
            MenuItem::action("Show In…", ShowIn),
            MenuItem::action("More Like This", MoreLikeThis),
            MenuItem::action("Who Is This?… or Rename Album…", NamePerson),
            MenuItem::action("Describe in Words", Describe),
            MenuItem::action(system::SHOW_FILE, ShowInFinder),
            MenuItem::action("Open in Maps", ShowOnMap),
        ]),
        // What it does, it does to the cloud library on screen, or to Pica's own
        // albums and people.
        Menu::new(if HAS_CLOUDS { "Cloud" } else { "Albums" }).items([
            MenuItem::action("Favorite", Favorite),
            MenuItem::action("Hide", Hide),
            MenuItem::action("Add to Album…", AddToAlbum),
            MenuItem::separator(),
            MenuItem::action(
                "Take Out of Album or from Somebody, Remove Album, or Move to Its Trash",
                Discard,
            ),
            MenuItem::action("Put Back from Its Trash", Recover),
            MenuItem::separator(),
            MenuItem::action("Upload…", Upload),
            MenuItem::separator(),
            MenuItem::action("Copy Link for Yourself", CopyLink),
            MenuItem::action("Copy Link for Anyone…", ShareLink),
            MenuItem::action("Stop Sharing", StopSharing),
        ]),
        Menu::new("View").items([
            MenuItem::action("All Photos", ShowEverything),
            MenuItem::action("Library", ShowLibrary),
            MenuItem::action("Next Source", NextSource),
            MenuItem::action("Previous Source", PreviousSource),
            MenuItem::separator(),
            MenuItem::action("Grid", Arrange(Arrangement::Grid)),
            MenuItem::action("Gallery", Arrange(Arrangement::Gallery)),
            MenuItem::action("Events", Arrange(Arrangement::Events)),
            MenuItem::action("Timeline", Arrange(Arrangement::Timeline)),
            MenuItem::action("Map", Arrange(Arrangement::Map)),
            MenuItem::action("Next of These", NextArrangement),
            MenuItem::action("Whole Timeline or Map", ShowAllOfIt),
            MenuItem::action("Oldest or Newest First", TurnAround),
            MenuItem::action("Timeline With or Without Gaps", SkipGaps),
            MenuItem::action("People in Your Photos", ShowPeople),
            MenuItem::action("Things in Your Photos", ShowThings),
            MenuItem::action("On This Day", OnThisDay),
            MenuItem::separator(),
            MenuItem::action("Slideshow", Play),
            MenuItem::action("Save Slideshow as a Video…", SaveShow),
            MenuItem::action("Slideshows in 3D or Flat", ToggleDepth),
            MenuItem::action("3D Wall", ShowWall),
            MenuItem::action("Slideshows With or Without Music", ToggleMusic),
            MenuItem::action("Choose Music…", ChooseMusic),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new("Video").items([
                MenuItem::action("Play or Pause", PlayVideo),
                MenuItem::action("Play Live Photo", PlayClip),
                MenuItem::action("5 Seconds Back", SkipBack),
                MenuItem::action("5 Seconds On", SkipOn),
                MenuItem::action("Sound On or Off", ToggleSound),
            ])),
            MenuItem::separator(),
            MenuItem::action("Unfold or Fold Stack", ToggleStack),
            MenuItem::action("Stacks On or Off", ToggleStacks),
            MenuItem::separator(),
            MenuItem::action("No Filter", ShowAll),
            MenuItem::action("Only Picks", ShowOnly(Flag::Pick)),
            MenuItem::action("Only Undecided", ShowOnly(Flag::Undecided)),
            MenuItem::action("Only Rejects", ShowOnly(Flag::Reject)),
            MenuItem::action("Only Edited", ShowEdited),
            MenuItem::action("Auto Picks", ShowAuto(Auto::Best)),
            MenuItem::action("Auto Rejects", ShowAuto(Auto::Rejects)),
            MenuItem::action("Only in Some Places…", Places),
            MenuItem::submenu(Menu::new("At Least").items([
                MenuItem::action("★", ShowStars(1)),
                MenuItem::action("★★", ShowStars(2)),
                MenuItem::action("★★★", ShowStars(3)),
                MenuItem::action("★★★★", ShowStars(4)),
                MenuItem::action("★★★★★", ShowStars(5)),
            ])),
            MenuItem::separator(),
            MenuItem::action("All About a Photo", Info),
            MenuItem::action("Collages", ShowCollages),
            MenuItem::action("Tray", ShowTray),
            MenuItem::action("Statistics", Statistics),
            MenuItem::action("Console", ToggleConsole),
            MenuItem::separator(),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Actual Size", ActualSize),
            MenuItem::action("Whole Photo", WholePhoto),
            MenuItem::action("Look Around in a 360° Photo", LookAround),
            MenuItem::action("360° Photo as a Tiny Planet", TinyPlanet),
            MenuItem::action("Strip of Photos", ToggleStrip),
            MenuItem::separator(),
            MenuItem::action("Show Original", ShowOriginal),
            MenuItem::action("Split with Original", SplitView),
            MenuItem::action("Side by Side", SideBySide),
            MenuItem::action("Compare Photos", ComparePhotos),
            MenuItem::separator(),
            MenuItem::action("Clean Up", CleanUp),
            MenuItem::action("Suggested Albums", SuggestAlbums),
            MenuItem::separator(),
            MenuItem::action("Newest", First),
            MenuItem::action("Oldest", Last),
        ]),
    ];
    all.into_iter().filter_map(only_here).collect()
}
