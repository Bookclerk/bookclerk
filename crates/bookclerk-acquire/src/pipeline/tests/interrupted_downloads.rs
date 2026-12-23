//! What a failed download leaves for later: the same job's next attempt
//! resumes it, also after a restart, and once the job has ended the
//! title's next acquire does.

use super::*;

/// Ends the acquire job `id` with a failure no retry follows.
async fn end_job(store: &LibraryStore, id: &str) {
    let claimed = store
        .claim_next_job(bookclerk_library::JobResourceClass::Network, "worker", 60)
        .await
        .unwrap()
        .expect("the job is due");
    assert_eq!(claimed.id, id);
    assert!(store
        .fail_job_without_retry(&claimed.fence().unwrap(), "handler", "gone")
        .await
        .unwrap());
}

/// Leaves `bytes` of a download in the resume folder of `req`.
async fn leave_partial(req: &AcquireRequest, bytes: usize) -> PathBuf {
    let dir = resume_dir_for(req);
    tokio::fs::create_dir_all(&dir).await.unwrap();
    tokio::fs::write(dir.join("part-0001"), vec![0u8; bytes])
        .await
        .unwrap();
    dir
}

/// A second attempt of a job, as after a restart of the host, works in the
/// folder the first one filled; another job of the title takes it over only
/// once that job has ended.
#[tokio::test]
async fn an_ended_jobs_download_is_resumed_by_the_titles_next_acquire() {
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path();
    let work_dir = cache.join("acquire").join("B00TEST");
    let first = job_id(&store).await;
    let first_req = dummy_req(cache, Some(first.clone()), Some(1_000));
    let left = leave_partial(&first_req, 30).await;
    // An attempt that never cleaned up left its reservation too.
    store
        .reserve_job_temp_path(&first, &left.to_string_lossy(), 30, 1_000)
        .await
        .unwrap();
    prepare_work_dir(&store, &first_req, &work_dir)
        .await
        .unwrap();
    assert_eq!(dir_size(&left).await, 30, "the job's next attempt has it");

    let other = dummy_req(
        cache,
        Some("acquire-0f8fad5b-d9cb-469f-a165-70867728950e".into()),
        Some(1_000),
    );
    resume::take_over_ended_downloads(&store, &other)
        .await
        .unwrap();
    assert!(left.exists(), "a job still to run keeps its folder");
    assert!(!resume_dir_for(&other).exists());

    end_job(&store, &first).await;
    let second = job_id(&store).await;
    let second_req = dummy_req(cache, Some(second.clone()), Some(1_000));
    resume::take_over_ended_downloads(&store, &second_req)
        .await
        .unwrap();
    assert!(!left.exists());
    let taken = resume_dir_for(&second_req);
    assert_eq!(dir_size(&taken).await, 30, "the partial download moved");
    assert_eq!(reserved_for(&store, &first, &left).await.unwrap(), 0);

    // With a folder of its own, a job leaves the ended one's behind.
    leave_partial(&first_req, 10).await;
    resume::take_over_ended_downloads(&store, &second_req)
        .await
        .unwrap();
    assert!(!left.exists());
    assert_eq!(dir_size(&taken).await, 30);
}

/// Partial downloads of ended jobs give way to an acquire that is short of
/// scratch, and stay while there is room.
#[tokio::test]
async fn ended_downloads_of_other_titles_go_when_scratch_is_short() {
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path();
    let work_dir = cache.join("acquire").join("B00TEST");
    let ended = job_id(&store).await;
    let mut abandoned = dummy_req(cache, Some(ended.clone()), None);
    abandoned.asin = "B00OTHER".into();
    let left = leave_partial(&abandoned, 60).await;
    end_job(&store, &ended).await;

    let job = job_id(&store).await;
    let roomy = dummy_req(cache, Some(job.clone()), Some(1_000));
    prepare_work_dir(&store, &roomy, &work_dir).await.unwrap();
    assert!(left.exists(), "there is room beside it");
    cleanup_work_dir(&store, Some(&job), &work_dir).await;
    let tight = dummy_req(cache, Some(job), Some(60));
    prepare_work_dir(&store, &tight, &work_dir)
        .await
        .expect("the abandoned download gives way");
    assert!(!left.exists());
}

/// An acquire of the companion PDF alone removes its own resume folder at
/// the end, so it leaves an ended job's audio download where the title's
/// next audio acquire finds it.
#[tokio::test]
async fn a_pdf_only_acquire_leaves_the_ended_audio_download() {
    let store = test_store().await;
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    let ended = job_id(&store).await;
    let ended_req = dummy_req(&cache, Some(ended.clone()), Some(1_000));
    let left = leave_partial(&ended_req, 30).await;
    end_job(&store, &ended).await;

    let mut pdf = dummy_req(&cache, Some(job_id(&store).await), Some(1_000));
    pdf.options.download_pdf = true;
    let puts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let destinations = counting_destinations(&tmp.path().join("dest"), puts);
    acquire_pdf_only(
        &store,
        &destinations,
        &pdf,
        &QuotaBurstSource {
            chunk: 600,
            chunks: 4,
        },
    )
    .await
    .expect_err("the fetch passes the quota");
    assert!(!resume_dir_for(&pdf).exists());
    assert_eq!(dir_size(&left).await, 30, "the audio download stays");
}
