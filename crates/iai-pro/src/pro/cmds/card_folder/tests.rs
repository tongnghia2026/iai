use super::*;

fn card(front: bool, number: Option<&str>) -> Seen {
    seen(front, true, number)
}

fn seen(front: bool, known: bool, number: Option<&str>) -> Seen {
    Seen {
        ready: Ready {
            image: image::RgbaImage::new(1, 1),
            found: None,
            cut: None,
        },
        path: String::new(),
        front,
        known,
        number: number.map(str::to_string),
    }
}

fn lines(text: &[&str]) -> Vec<String> {
    text.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_back_gives_its_number_when_the_nine_digits_read_alike_twice() {
    let read = lines(&[
        "IDVNM0900012345079090001234<<1",
        "9001011M3501012VNM<<<<<<<<<<<4",
        "NGUYEN<<VAN<MAU<<<<<<<<<<<<<<<",
    ]);
    assert_eq!(machine_lines(&read), Some("079090001234".to_string()));
    // A digit misread in one of the two: no number.
    let misread = lines(&["IDVNM0900012345079090001235<<1", "NGUYEN<<VAN<MAU<<<<<<"]);
    assert_eq!(machine_lines(&misread), None);
    // Spaces the reader put in, and lower case, do not matter.
    let spaced = lines(&["idvnm 090001234 5 079090001234 <<1"]);
    assert_eq!(machine_lines(&spaced), Some("079090001234".to_string()));
    // The card's edge out of the photo, `IDVNM` not all read: the number
    // by its check digit.
    let clipped = lines(&["DVNM1600000016079160000001<<3", "GUYEN<TMAU"]);
    assert_eq!(machine_lines(&clipped), Some("079160000001".to_string()));
    let wrong_check = lines(&["DVNM1600000017079160000001<<3"]);
    assert_eq!(machine_lines(&wrong_check), None);
}

#[test]
fn fronts_find_their_backs_by_number_and_the_rest_by_the_order_they_came() {
    let cards = vec![
        // 0, 1: two people, each side's number read, sent crossed over.
        card(true, Some("079163000000")),
        card(false, Some("079163000001")),
        card(false, Some("079163000000")),
        card(true, Some("079163000001")),
        // 4, 5: a front and a back sent one after the other, a number unread.
        card(true, None),
        card(false, Some("079163000003")),
        // 6: a back alone.
        card(false, Some("079163000004")),
        // 7, 8: next to each other, but both read and not the same person
        // (one digit apart: people registered together).
        card(true, Some("079163000005")),
        card(false, Some("079163000006")),
        // 9, 10: a card of no side known before a back: not put together.
        seen(true, false, None),
        card(false, None),
    ];
    let Paired { people, twice } = pair(&cards);
    assert!(twice.is_empty());
    assert!(check(&cards, &people, &twice).is_empty());
    let sides: Vec<(Option<usize>, Option<usize>, bool)> = people
        .iter()
        .map(|p| (p.front, p.back, p.by_number))
        .collect();
    assert_eq!(
        sides,
        vec![
            (Some(0), Some(2), true),
            (Some(3), Some(1), true),
            (Some(4), Some(5), false),
            (None, Some(6), false),
            (Some(7), None, false),
            (None, Some(8), false),
            (Some(9), None, false),
            (None, Some(10), false),
        ]
    );
    assert_eq!(people[0].number.as_deref(), Some("079163000000"));
    assert_eq!(people[2].number.as_deref(), Some("079163000003"));
}

#[test]
fn a_card_sent_twice_is_laid_out_once_beside_the_back_sent_with_it() {
    let (a, b, c) = (
        Some("079083000036"),
        Some("079083000150"),
        Some("079171000216"),
    );
    let cards = vec![
        // 0: A's front; 2, 3: A's front taken again, sent with A's back.
        card(true, a),
        card(true, Some("079078000052")),
        card(true, a),
        card(false, a),
        // 4, 5: B's front twice; 6: B's back, its number unread.
        card(true, b),
        card(true, b),
        card(false, None),
        // 7, 8: C's front twice, no back.
        card(true, c),
        card(true, c),
    ];
    let Paired { people, twice } = pair(&cards);
    let sides: Vec<(Option<usize>, Option<usize>, bool)> = people
        .iter()
        .map(|p| (p.front, p.back, p.by_number))
        .collect();
    assert_eq!(
        sides,
        vec![
            (Some(1), None, false),
            (Some(2), Some(3), true),
            (Some(5), Some(6), false),
            (Some(7), None, false),
        ]
    );
    assert_eq!(twice, vec![0, 4, 8]);
    assert!(check(&cards, &people, &twice).is_empty());
}

#[test]
fn the_check_finds_a_pairing_gone_wrong() {
    let cards = vec![
        card(true, Some("079083000036")),
        card(false, Some("079083000150")),
        card(true, Some("079083000150")),
    ];
    let people = vec![
        Person {
            front: Some(0),
            back: Some(1),
            by_number: false,
            number: Some("079083000036".into()),
        },
        Person {
            front: Some(2),
            back: None,
            by_number: false,
            number: Some("079083000150".into()),
        },
    ];
    assert_eq!(check(&cards, &people, &[]), vec![0, 1, 2]);
    // A card left out as laid out already when it is not.
    let alone = vec![Person {
        front: Some(0),
        back: None,
        by_number: false,
        number: Some("079083000036".into()),
    }];
    assert_eq!(check(&cards, &alone, &[1, 2]), vec![1, 2]);
}

/// Folders made at random, sent in any order with retakes and numbers
/// unread: whatever `pair` makes passes the check, and a front and back of
/// one number read are always side by side.
#[test]
fn any_folder_is_paired_so_that_the_check_passes() {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % n
    };
    for _ in 0..400 {
        let count = 1 + next(30) as usize;
        let cards: Vec<Seen> = (0..count)
            .map(|_| {
                let number = format!("0790830001{:02}", next(12));
                let read = next(5) > 0;
                seen(next(2) == 0, next(12) > 0, read.then_some(number.as_str()))
            })
            .map(|mut c| {
                if !c.known {
                    c.number = None;
                }
                c
            })
            .collect();
        let Paired { people, twice } = pair(&cards);
        assert!(check(&cards, &people, &twice).is_empty());
        for p in &people {
            if let Some(x) = p.number.as_deref() {
                let other_side = cards.iter().enumerate().any(|(i, c)| {
                    c.number.as_deref() == Some(x)
                        && Some(i) != p.front
                        && Some(i) != p.back
                        && !twice.contains(&i)
                });
                assert!(!other_side, "a card of {x} laid out apart from it");
            }
        }
    }
}

#[test]
fn the_lines_of_a_band_are_found_where_the_ink_is() {
    // Two dark bars on white: two lines.
    let band = image::RgbaImage::from_fn(300, 120, |_, y| {
        if (20..40).contains(&y) || (70..95).contains(&y) {
            image::Rgba([20, 20, 20, 255])
        } else {
            image::Rgba([240, 240, 235, 255])
        }
    });
    let found = text_lines(&band, None);
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|s| s.width() == 300 && s.height() > 20));
}

#[test]
fn lines_run_together_are_parted_on_a_second_look() {
    // Three lines on a busy background: one run of ink at first, three on
    // the second look.
    let busy = image::RgbaImage::from_fn(300, 120, |x, y| {
        let line = (10..30).contains(&y) || (40..60).contains(&y) || (70..90).contains(&y);
        if line || x % 7 == 0 {
            image::Rgba([20, 20, 20, 255])
        } else {
            image::Rgba([240, 240, 235, 255])
        }
    });
    assert_eq!(text_lines(&busy, None).len(), 1);
    assert_eq!(text_lines(&busy, Some(30.0)).len(), 3);
    // Three lines blurred into one run: cut by their pitch.
    let blurred = image::RgbaImage::from_fn(300, 120, |_, y| {
        if (10..100).contains(&y) {
            image::Rgba([20, 20, 20, 255])
        } else {
            image::Rgba([240, 240, 235, 255])
        }
    });
    assert_eq!(text_lines(&blurred, None).len(), 1);
    assert_eq!(text_lines(&blurred, Some(30.0)).len(), 3);
}

/// 02/11 (folder 11): a front whose twelve digits read two places off
/// the back's checked number, the back sent last of the folder, is that
/// back's person: put together, not each left alone pages apart. Numbers
/// further apart stay apart.
#[test]
fn a_front_and_back_read_a_few_digits_apart_are_one_person() {
    let cards = vec![
        card(true, Some("079207000571")),
        // Registered together with the front above: apart in the serial.
        card(false, Some("079207000572")),
        card(false, Some("074207009431")),
        card(true, Some("079204000863")),
        card(false, Some("079204000863")),
        card(true, Some("072209000124")),
        card(false, Some("079211000571")),
    ];
    let Paired { people, twice } = pair(&cards);
    assert!(twice.is_empty());
    let with = |i: usize| {
        people
            .iter()
            .find(|p| p.front == Some(i) || p.back == Some(i))
            .unwrap()
    };
    let mixed = with(0);
    assert_eq!((mixed.front, mixed.back), (Some(0), Some(6)));
    assert!(!mixed.by_number, "put together by a guess, to be looked at");
    assert_eq!(mixed.number.as_deref(), Some("079211000571"));
    let sides = |i: usize| (with(i).front, with(i).back);
    assert_eq!(sides(1), (None, Some(1)), "registered together");
    assert_eq!(sides(2), (None, Some(2)), "too far apart");
    assert_eq!(sides(5), (Some(5), None));
    assert!(with(3).by_number);
    assert!(
        check(&cards, &people, &twice).contains(&0),
        "its numbers differ"
    );
}

/// 02/11: photos looked at go into a folder inside their own, a name
/// taken there given a number, and what moved is said.
#[test]
fn photos_move_into_a_folder_a_name_taken_numbered() {
    let dir = std::env::temp_dir().join(format!("iai_card_move_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(DONE_FOLDER)).unwrap();
    std::fs::write(dir.join(DONE_FOLDER).join("a.jpg"), b"old").unwrap();
    for name in ["a.jpg", "b.png"] {
        std::fs::write(dir.join(name), name.as_bytes()).unwrap();
    }
    let paths: Vec<String> = ["a.jpg", "b.png", "gone.jpg"]
        .iter()
        .map(|n| dir.join(n).display().to_string())
        .collect();
    let moved = move_into(&dir.join(DONE_FOLDER), &paths);
    assert_eq!(moved.len(), 2, "the missing photo is not said to move");
    let a = std::path::PathBuf::from(&moved[&paths[0]]);
    assert_eq!(a.file_name().unwrap(), "a (1).jpg");
    assert_eq!(std::fs::read(&a).unwrap(), b"a.jpg");
    assert_eq!(
        std::fs::read(dir.join(DONE_FOLDER).join("a.jpg")).unwrap(),
        b"old",
        "what was there stays"
    );
    assert!(dir.join(DONE_FOLDER).join("b.png").is_file());
    assert!(!dir.join("a.jpg").exists() && !dir.join("b.png").exists());
    // The folder's own photos no longer count those moved.
    assert!(photos(&dir).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 16/11: the VNeID screenshots of a folder (591×1280, 1284×2778,
/// 868×1888, an older phone's 1080×1920) are laid out, not left out; a
/// camera's portrait photo (3:4) and a landscape one are not.
#[test]
fn a_phone_screenshot_is_told_from_a_photo_by_its_shape() {
    for (w, h) in [(591, 1280), (1284, 2778), (868, 1888), (1080, 1920)] {
        assert!(screen_shaped(w, h), "{w}×{h} is a screenshot");
    }
    for (w, h) in [(3000, 4000), (2250, 3000), (4000, 3000), (0, 100)] {
        assert!(!screen_shaped(w, h), "{w}×{h} is not");
    }
}

/// Lay out the ID cards of `IAI_CARD_FOLDER` as the menu does, saying who
/// was found and what was read (needs the OCR model on this machine).
#[test]
#[ignore = "probe: needs IAI_CARD_FOLDER and the OCR model"]
fn probe_card_folder() {
    let Some(dir) = std::env::var_os("IAI_CARD_FOLDER") else {
        return;
    };
    let model = ocr::model_path().expect("the OCR model");
    let reader = Mutex::new(LineReader::load(&model).expect("the OCR model"));
    let started = std::time::Instant::now();
    // Made here, not first from the pool threads (see `CardSheet::plan`).
    super::super::card_sheet::known();
    let cards: Vec<Seen> = photos(Path::new(&dir))
        .expect("the folder")
        .into_par_iter()
        .flat_map(|p| look_all(&p.display().to_string(), &reader))
        .collect();
    for (i, c) in cards.iter().enumerate() {
        if let Some(dump) = std::env::var_os("IAI_CARD_DUMP") {
            let _ = c
                .ready
                .image
                .save(Path::new(&dump).join(format!("{i:03}.png")));
        }
        let cut = c.ready.cut.as_ref();
        println!(
            "{i:02} {} {:?} kind={:?} doubt={:?} score={:?} {}",
            if c.front { "front" } else { "back " },
            c.number,
            cut.map(|c| c.kind.as_str()),
            cut.map(|c| c.doubtful),
            c.ready.found.as_ref().and_then(|f| f.found),
            file_name(&c.path).chars().take(16).collect::<String>()
        );
    }
    let Paired { people, twice } = pair(&cards);
    for p in &people {
        println!("{:?}", (p.front, p.back, p.by_number, &p.number));
    }
    println!(
        "twice {twice:?}; check {:?}",
        check(&cards, &people, &twice)
    );
    println!("{} cards in {:?}", cards.len(), started.elapsed());
}
