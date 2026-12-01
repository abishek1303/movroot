export function FileDetailsContent({
  summary,
  category,
  tags,
  observations,
}: {
  summary: string;
  category: string;
  tags: string[];
  observations: string[];
}) {
  return (
    <>
      <p className="file-details-summary">{summary}</p>
      <p className="file-details-category">{category}</p>
      {tags.length > 0 && (
        <ul className="file-details-tags" aria-label="Tags">
          {tags.map((tag, index) => (
            <li key={index}>{tag}</li>
          ))}
        </ul>
      )}
      {observations.length > 0 && (
        <section className="file-details-observations">
          <h3>Observations</h3>
          <ul>
            {observations.map((observation, index) => (
              <li key={index}>{observation}</li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}
